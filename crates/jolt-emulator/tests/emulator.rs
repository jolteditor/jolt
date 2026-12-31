use jolt_emulator::{Clipboard, Emulator, Event, Options, Place, ScreenChange};
use jolt_terminal::*;

fn emulator(columns: u16, rows: u16) -> Emulator {
    let options = Options {
        size: Size { columns, rows },
        cell: CellSize { width: 8, height: 16 },
        history_bytes: 1 << 20,
        term: "xterm-256color".into(),
    };
    Emulator::new(&options).expect("an emulator")
}

fn read(emulator: &Emulator, place: Place) -> Line {
    emulator.row(place).line
}

fn text(emulator: &Emulator, place: Place) -> String {
    read(emulator, place).text
}

fn screen(emulator: &Emulator) -> Vec<String> {
    (0..emulator.size().rows.into()).map(|row| text(emulator, Place::Screen(row))).collect()
}

fn answer(emulator: &mut Emulator) -> String {
    let events = emulator.take_events().into_iter();
    let answers = events.filter_map(|event| if let Event::Answer(answer) = event { Some(answer) } else { None });
    String::from_utf8(answers.flatten().collect()).expect("text")
}

#[test]
fn shows_what_programs_write() {
    let mut emulator = emulator(10, 3);
    emulator.write(b"one\r\ntwo ");
    assert_eq!(screen(&emulator), ["one", "two ", ""]);
    assert_eq!(emulator.cursor(), Cursor { column: 4, row: 1, is_visible: true });
    // A character in two parts.
    let word = "Grüße".as_bytes();
    emulator.write(&word[..3]);
    emulator.write(&word[3..]);
    assert_eq!(text(&emulator, Place::Screen(1)), "two Grüße");
    emulator.write(b"\x1b[?25l\x1b]2;a title\x07");
    assert!(!emulator.cursor().is_visible);
    assert_eq!(emulator.title(), "a title");
}

#[test]
fn styles_and_links() {
    let mut emulator = emulator(40, 2);
    emulator.write(b"a\x1b[1;31mred\x1b[0m \x1b[4:3;58;2;1;2;3mwave\x1b[0m\x1b[48;5;200m  \x1b[0m");
    let line = read(&emulator, Place::Screen(0));
    assert_eq!(line.text, "ared wave  ");
    let red = CellStyle { bold: true, foreground: Color::Palette(1), ..CellStyle::default() };
    let wave = CellStyle { underline: Underline::Curly, underline_color: Color::Rgb(Rgb(1, 2, 3)), ..CellStyle::default() };
    let filled = CellStyle { background: Color::Palette(200), ..CellStyle::default() };
    assert_eq!(line.styles, [(1..4, red), (5..9, wave), (9..11, filled)]);

    emulator.write(b"\r\n\x1b[9;53mx\x1b[0m \x1b]8;;https://example.com\x1b\\li\x1b[2mnk\x1b[0m\x1b]8;;\x1b\\ end");
    let line = read(&emulator, Place::Screen(1));
    assert_eq!(line.text, "x link end");
    assert_eq!(line.links, [(2..6, "https://example.com".into())]);
    assert_eq!(line.styles[0].1, CellStyle { strikethrough: true, overline: true, ..CellStyle::default() });
    assert_eq!(line.styles[1], (4..6, CellStyle { faint: true, ..CellStyle::default() }));
}

#[test]
fn wide_characters_and_accents() {
    let mut emulator = emulator(8, 2);
    emulator.write("你e\u{301}👍x".as_bytes());
    let row = read(&emulator, Place::Screen(0));
    let cells: Vec<_> = row.cells().map(|(range, columns)| (&row.text[range], columns)).collect();
    assert_eq!(cells, [("你", 2), ("e\u{301}", 1), ("👍", 2), ("x", 1)]);
    // Cells with only a background color.
    emulator.write(b"\r\n\x1b[48;2;9;8;7m\x1b[K");
    let row = read(&emulator, Place::Screen(1));
    let filled = CellStyle { background: Color::Rgb(Rgb(9, 8, 7)), ..CellStyle::default() };
    assert_eq!((row.text, row.styles), (" ".repeat(8), vec![(0..8, filled)]));
}

#[test]
fn long_lines_wrap_and_unwrap() {
    let mut emulator = emulator(5, 4);
    emulator.write(b"abcdefgh\r\nij");
    assert_eq!(screen(&emulator), ["abcde", "fgh", "ij", ""]);
    let wrapped: Vec<_> = (0..4).map(|row| emulator.is_wrapped(Place::Screen(row))).collect();
    assert_eq!(wrapped, [true, false, false, false]);
    emulator.resize(Size { columns: 10, rows: 4 }, CellSize::default()).expect("resized");
    assert_eq!(screen(&emulator)[..2], ["abcdefgh", "ij"]);
}

#[test]
fn tells_which_rows_have_changed() {
    let mut emulator = emulator(10, 4);
    emulator.take_changes();
    assert_eq!(emulator.take_changes(), ScreenChange::Nothing);
    emulator.write(b"a\x1b[3;1Hc");
    let ScreenChange::Rows(rows) = emulator.take_changes() else { panic!("some rows") };
    assert!(rows.contains(&0) && rows.contains(&2) && !rows.contains(&3), "{rows:?}");
    assert_eq!(emulator.take_changes(), ScreenChange::Nothing);
    emulator.write(b"\x1b[?1049h");
    assert_eq!(emulator.take_changes(), ScreenChange::All);
    assert!(emulator.is_alternate());
}

#[test]
fn counts_the_rows_that_go_into_the_history() {
    let mut emulator = emulator(10, 3);
    assert_eq!((emulator.history_len(), emulator.history_since_mark()), (0, Some(0)));
    emulator.write(b"1\r\n2\r\n3\r\n4\r\n5");
    assert_eq!((emulator.history_len(), emulator.history_since_mark()), (2, Some(2)));
    assert_eq!((text(&emulator, Place::History(0)), text(&emulator, Place::History(1))), ("1".into(), "2".into()));
    emulator.mark_history();
    assert_eq!(emulator.history_since_mark(), Some(0));
    emulator.write(b"\r\n6");
    assert_eq!(emulator.history_since_mark(), Some(1));
    // `clear` with its history.
    emulator.write(b"\x1b[3J");
    assert_eq!((emulator.history_len(), emulator.history_since_mark()), (0, None));
}

#[test]
fn the_history_has_a_limit() {
    let mut emulator = emulator(80, 24);
    let line = [b"x".repeat(79), b"\r\n".to_vec()].concat();
    emulator.write(&line.repeat(200_000));
    let kept = emulator.history_len();
    assert!((100..100_000).contains(&kept), "{kept}");
    // All marked rows are gone.
    assert_eq!(emulator.history_since_mark(), None);
}

#[test]
fn answers_programs() {
    let mut emulator = emulator(80, 24);
    emulator.write(b"\x1b[5;7H\x1b[6n");
    assert_eq!(answer(&mut emulator), "\x1b[5;7R");
    emulator.write(b"\x1b[>q");
    assert_eq!(answer(&mut emulator), "\x1bP>|Jolt\x1b\\");
    emulator.write(b"\x1b[16t\x1b[18t");
    assert_eq!(answer(&mut emulator), "\x1b[6;16;8t\x1b[8;24;80t");
    // Images aren't there.
    emulator.write(b"\x1b_Gi=1,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    assert_eq!(answer(&mut emulator), "");
    emulator.write(b"\x07\x07");
    assert_eq!(emulator.take_events(), [Event::Bell]);
}

fn colors(is_dark: bool) -> Colors {
    let ansi = std::array::from_fn(|index| Rgb(index as u8, 0, 0));
    Colors { foreground: Rgb(1, 2, 3), background: Rgb(4, 5, 6), ansi, is_dark }
}

#[test]
fn knows_the_theme() {
    let mut emulator = emulator(80, 24);
    emulator.write(b"\x1b[?996n");
    assert_eq!(answer(&mut emulator), "");
    emulator.set_colors(&colors(true));
    emulator.write(b"\x1b[?996n\x1b]11;?\x1b\\");
    assert_eq!(answer(&mut emulator), "\x1b[?997;1n\x1b]11;rgb:0404/0505/0606\x1b\\");
    assert_eq!((emulator.palette()[3], emulator.palette()[231]), (Rgb(3, 0, 0), Rgb(255, 255, 255)));
    // Only programs that want to know are told.
    emulator.set_colors(&colors(false));
    assert_eq!(answer(&mut emulator), "");
    emulator.write(b"\x1b[?2031h");
    emulator.set_colors(&colors(true));
    assert_eq!(answer(&mut emulator), "\x1b[?997;1n");
}

#[test]
fn cursors_and_modes() {
    let mut emulator = emulator(80, 24);
    let bar = CursorLook { shape: CursorShape::Bar, blinks: true };
    emulator.set_cursor_look(bar);
    assert_eq!(emulator.cursor_look(), bar);
    emulator.write(b"\x1b[4 q");
    assert_eq!(emulator.cursor_look(), CursorLook { shape: CursorShape::Underline, blinks: false });
    emulator.write(b"\x1b[0 q");
    assert_eq!(emulator.cursor_look(), bar);

    assert_eq!(emulator.modes().mouse, MouseTracking::None);
    emulator.write(b"\x1b[?1002h\x1b[?2004h\x1b[?2026h\x1b[?1004h");
    let modes = emulator.modes();
    assert_eq!(modes.mouse, MouseTracking::Drags);
    assert!(modes.brackets_paste && modes.holds_screen && modes.wants_focus);
}

#[test]
fn progress_of_programs() {
    let mut emulator = emulator(80, 24);
    emulator.write(b"\x1b]9;4;1;40\x07");
    assert_eq!(emulator.progress(), Some(Progress::Normal(Some(40))));
    emulator.write(b"\x1b]9;4;3\x07");
    assert_eq!(emulator.progress(), Some(Progress::Indeterminate));
    emulator.write(b"\x1b]9;4;0\x07");
    assert_eq!(emulator.progress(), None);
}

#[test]
fn programs_can_copy() {
    let mut emulator = emulator(80, 24);
    emulator.write(b"\x1b]52;c;SGVsbG8=\x07");
    assert_eq!(emulator.take_events(), [Event::Copy { to: Clipboard::Standard, text: Some("Hello".into()) }]);
    emulator.allow_copying(false);
    emulator.write(b"\x1b]52;c;SGVsbG8=\x07");
    assert_eq!(emulator.take_events(), []);
}

#[test]
fn keys() {
    let mut emulator = emulator(80, 24);
    let key = |emulator: &mut Emulator, event: &KeyEvent| String::from_utf8(emulator.encode_key(event)).expect("text");
    let up = KeyEvent::new(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(key(&mut emulator, &up), "\x1b[A");
    emulator.write(b"\x1b[?1h");
    assert_eq!(key(&mut emulator, &up), "\x1bOA");
    assert_eq!(key(&mut emulator, &KeyEvent::typed(Key::A, "a")), "a");
    let control_c = KeyEvent { unshifted: Some('c'), ..KeyEvent::new(Key::C, Modifiers::CONTROL) };
    assert_eq!(key(&mut emulator, &control_c), "\x03");
    assert_eq!(key(&mut emulator, &KeyEvent { is_composing: true, ..KeyEvent::typed(Key::A, "a") }), "");
    // Option types a character or is used as Alt, whatever system the emulator runs on.
    let option_f = KeyEvent { modifiers: Modifiers::ALT, text: "ƒ".into(), unshifted: Some('f'), ..KeyEvent::typed(Key::F, "") };
    assert_eq!(key(&mut emulator, &option_f), "\x1bf");
    assert_eq!(key(&mut emulator, &KeyEvent { alt_types: true, ..option_f.clone() }), "ƒ");
    let alt_f = KeyEvent { text: "f".into(), ..option_f };
    assert_eq!(key(&mut emulator, &alt_f), "\x1bf");
    // Kitty's protocol tells programs when a key is released.
    let released = KeyEvent { action: KeyAction::Release, ..KeyEvent::typed(Key::A, "a") };
    assert_eq!(key(&mut emulator, &released), "");
    emulator.write(b"\x1b[>11u");
    assert_eq!(key(&mut emulator, &released), "\x1b[97;1:3u");
}

#[test]
fn mouse() {
    let mut emulator = emulator(80, 24);
    let press = MouseEvent { action: MouseAction::Press, button: Some(MouseButton::Left), column: 4, row: 2, modifiers: Modifiers::NONE };
    assert_eq!(emulator.encode_mouse(&press), b"");
    emulator.write(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(emulator.encode_mouse(&press), b"\x1b[<0;5;3M");
    assert_eq!(emulator.encode_mouse(&MouseEvent { action: MouseAction::Release, ..press }), b"\x1b[<0;5;3m");
    let wheel = MouseEvent { button: Some(MouseButton::WheelDown), modifiers: Modifiers::CONTROL, ..press };
    assert_eq!(emulator.encode_mouse(&wheel), b"\x1b[<81;5;3M");
    let motion = MouseEvent { action: MouseAction::Motion, button: None, ..press };
    assert_eq!(emulator.encode_mouse(&motion), b"");
}

#[test]
fn another_thread_can_have_it() {
    let mut emulator = emulator(10, 2);
    let emulator = std::thread::spawn(move || {
        emulator.write(b"there");
        emulator
    });
    assert_eq!(text(&emulator.join().expect("no panic"), Place::Screen(0)), "there");
}
