//! `Contents`, `Viewer` and `Shown` together: a client that applies the updates has the lines of the emulator.

use jolt_emulator::{Contents, Emulator, Options, Place};
use jolt_terminal::*;

fn contents(columns: u16, rows: u16) -> Contents {
    let options = Options { size: Size { columns, rows }, cell: CellSize::default(), history_bytes: 10 << 20, term: "xterm".into() };
    Contents::new(Emulator::new(&options).expect("an emulator"))
}

fn send(contents: &mut Contents, viewer: &mut Viewer, shown: &mut Shown) -> Update {
    let screen = contents.screen();
    send_screen(contents, &screen, viewer, shown)
}

fn send_screen(contents: &Contents, screen: &Screen, viewer: &mut Viewer, shown: &mut Shown) -> Update {
    let update = viewer.update(screen, |lines| contents.read(lines));
    shown.apply(update.clone()).expect("an update that fits");
    check(contents, screen, shown);
    update
}

/// Compares the client with the lines of the emulator, and the wrapped lines with its rows.
fn check(contents: &Contents, screen: &Screen, shown: &Shown) {
    assert_eq!((&shown.state, shown.cursor(), shown.extent()), (&screen.state, screen.cursor, screen.extent));
    let Extent { first, top, rows_above, end } = screen.extent;
    for (number, line) in (top..end).zip(&screen.lines) {
        assert_eq!(shown.line(number), Some(line), "line {number} of {:?}", screen.extent);
    }
    assert!(shown.line(end).is_none());
    if !screen.state.is_alternate {
        assert_eq!(shown.blocks, *screen.blocks);
        let blocks = shown.blocks.all();
        assert!(blocks.is_sorted_by(|one, next| one.line < next.line && first < next.line), "{blocks:?} in {:?}", screen.extent);
        assert!(blocks[blocks.len() - 1].line < end, "{blocks:?} in {:?}", screen.extent);
        for (number, line) in (first..top).zip(contents.read(first..top)) {
            let shown = shown.line(number).unwrap_or(&line);
            assert_eq!(without_spaces(shown), without_spaces(&line), "line {number} of {:?}", screen.extent);
        }
    }
    let Size { columns, rows } = screen.state.size;
    let mut shown_rows = Vec::new();
    for line in &screen.lines {
        let starts = line.rows(columns);
        for (index, start) in starts.iter().enumerate() {
            shown_rows.push(line.part(*start..starts.get(index + 1).copied().unwrap_or(line.text.len())).expect("a row"));
        }
    }
    let shown_rows: Vec<_> = shown_rows.into_iter().skip(rows_above as usize).collect();
    for row in 0..usize::from(rows) {
        let line = trimmed(contents.row(Place::Screen(row)).line);
        let shown = trimmed(shown_rows.get(row).cloned().unwrap_or_default());
        assert_eq!(line, shown, "row {row} of {} columns, {:?}", columns, screen.extent);
    }
}

/// For scrollback lines. If the wide character after an unused last column was erased, a new width drops that column in the emulator.
fn without_spaces(line: &Line) -> String {
    line.text.replace(' ', "")
}

/// Without unstyled spaces at the end.
fn trimmed(line: Line) -> Line {
    let styled = [line.styles.last().map(|(range, _)| range.end), line.links.last().map(|(range, _)| range.end)];
    let end = styled.into_iter().flatten().fold(line.text.trim_end_matches(' ').len(), usize::max);
    line.part(0..end).expect("a part")
}

fn text(shown: &Shown, number: u64) -> Option<&str> {
    shown.line(number).map(|line| line.text.as_str())
}

#[test]
fn typing_sends_only_the_letters() {
    let (mut contents, mut viewer, mut shown) = (contents(80, 24), Viewer::default(), Shown::default());
    contents.write(b"$ cargo");
    send(&mut contents, &mut viewer, &mut shown);
    contents.write(b" b");
    let update = send(&mut contents, &mut viewer, &mut shown);
    let cursor = Some(Cursor { column: 9, row: 0, is_visible: true });
    let changes = vec![Change { number: 0, start: 7, end: 0, middle: Line { text: " b".into(), ..Line::default() } }];
    assert_eq!(update, Update { cursor, changes, ..Update::default() });
    assert!(send(&mut contents, &mut viewer, &mut shown).is_empty());
}

#[test]
fn lines_keep_their_numbers() {
    let (mut contents, mut viewer, mut shown) = (contents(10, 3), Viewer::default(), Shown::default());
    for number in 0..10 {
        contents.write(format!("{number}\r\n").as_bytes());
        send(&mut contents, &mut viewer, &mut shown);
    }
    assert_eq!(shown.extent(), Extent { first: 0, top: 8, rows_above: 0, end: 11 });
    assert_eq!((text(&shown, 0), text(&shown, 9)), (Some("0"), Some("9")));
    // `clear`: the lines get new numbers.
    contents.write(b"\x1b[H\x1b[2J\x1b[3Jnew");
    send(&mut contents, &mut viewer, &mut shown);
    let Extent { first, top, .. } = shown.extent();
    assert!(first == top && top > 10);
    assert_eq!((text(&shown, 9), text(&shown, top)), (None, Some("new")));
}

#[test]
fn resizing_keeps_the_numbers() {
    let (mut contents, mut viewer, mut shown) = (contents(10, 3), Viewer::default(), Shown::default());
    for number in 0..20 {
        contents.write(format!("line {number} with more than one row\r\n").as_bytes());
    }
    send(&mut contents, &mut viewer, &mut shown);
    for (columns, rows) in [(20, 3), (7, 3), (50, 10), (10, 2), (80, 30), (10, 3)] {
        contents.resize(Size { columns, rows }, CellSize::default()).expect("resized");
        send(&mut contents, &mut viewer, &mut shown);
        assert_eq!((shown.extent().first, shown.extent().end), (0, 21), "{columns} x {rows}");
        assert_eq!(text(&shown, 7), Some("line 7 with more than one row"));
    }
}

#[test]
fn the_shell_marks_its_commands() {
    let (mut contents, mut viewer, mut shown) = (contents(10, 5), Viewer::default(), Shown::default());
    let mut write = |output: &str| {
        let marked = output.replace('<', "\x1b]1341;prompt_started\x07").replace('>', "\x1b]1341;prompt_finished\x07");
        contents.write(marked.replace('!', "\x1b]1341;command_started\x07").as_bytes());
        let update = send(&mut contents, &mut viewer, &mut shown);
        (shown.blocks.all().to_vec(), update.blocks)
    };
    let block = |line: u64, command: (u64, u32), exit_code: Option<i32>| {
        let (line_of_command, cell) = command;
        Block { line, command: Some(Position { line: line_of_command, cell }), is_started: exit_code.is_some(), exit_code }
    };
    assert_eq!(write("hello\r\n<~/a folder\r\n$ >").0, [Block::default(), block(1, (2, 2), None)]);
    // The command and its output wrap.
    let end = |code: i32| format!("\x1b]1341;command_finished;exit_code={code};current_directory=2f746d70\x07");
    let (blocks, _) = write(&format!("{}\r\n!{}\r\n{}<$ >", "c".repeat(15), "o".repeat(25), end(3)));
    let first = [Block::default(), block(1, (2, 2), Some(3)), block(4, (4, 2), None)];
    assert_eq!(blocks, first);
    // Only the new blocks are sent.
    assert_eq!(write("a").1, None);
    assert_eq!(write("\r\n<$ >").1, Some(NewBlocks { from: 5, blocks: vec![block(5, (5, 2), None)] }));
    // `clear` in a new block, which erases its own command.
    let (blocks, _) = write("clear\r\n!\x1b[H\x1b[2J\x1b[3J");
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].is_started);
    let (blocks, _) = write(&(end(0) + "<$ >"));
    let line = blocks[0].line;
    assert_eq!(blocks, [block(line, (line, 2), None)]);
    assert_eq!(contents.folder(), Some("/tmp"));
}

#[test]
fn the_alternate_screen_has_other_lines() {
    let (mut contents, mut viewer, mut shown) = (contents(10, 3), Viewer::default(), Shown::default());
    contents.write(b"1\r\n2\r\n3\r\n4");
    send(&mut contents, &mut viewer, &mut shown);
    let before = shown.extent();
    contents.write(b"\x1b[?1049h\x1b[Hvim");
    send(&mut contents, &mut viewer, &mut shown);
    assert_eq!((shown.extent().top, text(&shown, 0)), (0, Some("vim")));
    contents.write(b"\x1b[?1049l");
    let update = send(&mut contents, &mut viewer, &mut shown);
    assert_eq!(shown.extent(), before);
    assert_eq!((text(&shown, 0), update.changes), (Some("1"), vec![]));
}

#[test]
fn scrolling_sends_only_the_new_lines() {
    let (mut contents, mut viewer, mut shown) = (contents(80, 24), Viewer::default(), Shown::default());
    contents.write(b"\x1b[?1049h");
    (1..24).for_each(|row| contents.write(format!("\x1b[{row}Hsome text in line {row}").as_bytes()));
    send(&mut contents, &mut viewer, &mut shown);
    // A status line at the bottom, and one line further.
    contents.write(b"\x1b[1;23r\x1b[23H\nsome text in line 24\x1b[r");
    let update = send(&mut contents, &mut viewer, &mut shown);
    assert_eq!(update.moved, [Moved { from: 1, to: 0, count: 22 }]);
    assert_eq!(update.changes.len(), 1);
}

#[test]
fn much_output_is_skipped_and_can_be_asked_for() {
    let (mut contents, mut viewer, mut shown) = (contents(80, 24), Viewer::default(), Shown::default());
    contents.write(b"before\r\n");
    send(&mut contents, &mut viewer, &mut shown);
    (0..5000).for_each(|number| contents.write(format!("{number}\r\n").as_bytes()));
    let update = send(&mut contents, &mut viewer, &mut shown);
    assert!(update.skipped == Some(0..shown.extent().top) && update.changes.len() < 30);
    assert_eq!(text(&shown, 1), None);
    let mut updates = 0;
    while viewer.has_more() {
        send(&mut contents, &mut viewer, &mut shown);
        updates += 1;
    }
    let top = shown.extent().top;
    assert_eq!(updates, 5);
    assert_eq!((shown.missing(top - 1000..top), shown.missing(0..top)), (None, Some(0..top - 1000)));
    viewer.want(100..400);
    while viewer.has_more() {
        send(&mut contents, &mut viewer, &mut shown);
    }
    assert_eq!((shown.missing(100..400), text(&shown, 100)), (None, Some("99")));
}

#[test]
fn long_lines_are_split() {
    let (mut contents, mut viewer, mut shown) = (contents(10, 5), Viewer::default(), Shown::default());
    for _ in 0..30 {
        contents.write("0123456789".repeat(10).as_bytes());
        send(&mut contents, &mut viewer, &mut shown);
    }
    let lines: Vec<_> = (0..shown.extent().end).filter_map(|number| shown.line(number)).collect();
    let lengths: Vec<_> = lines.iter().map(|line| (line.text.len(), line.goes_on)).collect();
    assert_eq!(lengths, [(1000, true), (1000, true), (1000, false)]);
}

/// The same numbers for a seed on each computer.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % limit
    }

    fn output(&mut self, columns: u16, rows: u16) -> Vec<u8> {
        let (row, column) = (self.below(rows.into()) + 1, self.below(columns.into()) + 1);
        let words = ["a", "hello ", "你好", "e\u{301}", "👩‍👩‍👧", "  ", "0123456789", "日本語 text ", "ß"];
        let mark = |mark: &str| format!("\x1b]1341;{mark}\x07");
        match self.below(27) {
            0..6 => words[self.below(words.len() as u64) as usize].repeat(self.below(4) as usize + 1),
            6..11 => "\r\n".repeat(self.below(4) as usize + 1),
            11 => format!("\x1b[{row};{column}H"),
            12 => format!("\x1b[3{}m", self.below(8)),
            13 => format!("\x1b[48;5;{};1m", self.below(256)),
            14 => "\x1b[0m".into(),
            15 => ["\x1b[K", "\x1b[1K", "\x1b[J", "\x1b[2K", "\x1b[2J"][self.below(5) as usize].into(),
            16 => format!("\x1b[{}{}", self.below(3) + 1, ['L', 'M', 'P', '@', 'S', 'T', 'X'][self.below(7) as usize]),
            17 => format!("\x1b[{};{rows}r", row.min(u64::from(rows) - 1)),
            18 => "\x1b[r".into(),
            19 => ["\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049l", "\x1b[3J", "\x1bc"][self.below(5) as usize].into(),
            20 => format!("\x1b]8;;https://example.com/{}\x1b\\link\x1b]8;;\x1b\\", self.below(3)),
            21 => "x".repeat(self.below(300) as usize),
            22 => "\r".into(),
            23 => mark("prompt_started") + "$ " + &mark("prompt_finished"),
            24 => mark("command_started"),
            25 => mark(["command_finished;exit_code=0", "command_finished;exit_code=1"][self.below(2) as usize]),
            _ => "\x1bM".into(),
        }
        .into_bytes()
    }
}

/// `RUNS=5000 cargo test -p jolt-emulator random` tries more, `SEED=12` one of them again.
#[test]
fn random_output() {
    let number = |name: &str| std::env::var(name).ok().and_then(|value| value.parse().ok());
    let seeds = match number("SEED") {
        Some(seed) => seed..seed + 1,
        None => 0..number("RUNS").unwrap_or(150),
    };
    for seed in seeds {
        let result = std::panic::catch_unwind(|| random_run(seed));
        assert!(result.is_ok(), "SEED={seed}");
    }
}

fn random_run(seed: u64) {
    let mut random = Random(seed);
    let (mut columns, mut rows) = (12, 5);
    let mut contents = contents(columns, rows);
    let mut clients = [(Viewer::default(), Shown::default()), (Viewer::default(), Shown::default())];
    for step in 0..150 {
        for _ in 0..random.below(6) {
            let output = random.output(columns, rows);
            contents.write(&output);
        }
        if random.below(12) == 0 {
            (columns, rows) = (random.below(30) as u16 + 2, random.below(9) as u16 + 2);
            contents.resize(Size { columns, rows }, CellSize::default()).expect("resized");
        }
        // The second client is slower.
        let screen = contents.screen();
        for (index, (viewer, shown)) in clients.iter_mut().enumerate() {
            if index == 1 && step % 7 != 0 {
                viewer.skip(&screen);
                continue;
            }
            if random.below(10) == 0 {
                let from = random.below(100);
                viewer.want(from..from + 50);
            }
            send_screen(&contents, &screen, viewer, shown);
        }
    }
    // After the end each client gets all of the scrollback.
    contents.write(b"\x1b[?1049l");
    let screen = contents.screen();
    clients.iter_mut().for_each(|(viewer, _)| viewer.skip(&screen));
    for (viewer, shown) in &mut clients {
        while !send(&mut contents, viewer, shown).is_empty() || viewer.has_more() {}
        let Extent { first, top, .. } = shown.extent();
        assert_eq!(shown.missing(first..top), None);
    }
}
