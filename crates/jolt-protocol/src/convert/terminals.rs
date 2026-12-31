//! Those of `proto/terminal.proto`, `proto/terminal_lines.proto` and `proto/terminal_process.proto`.

use std::ops::Range;

use jolt_terminal::{
    Block, CellRun, CellSize, CellStyle, Change, Color, Colors, Cursor, CursorLook, CursorShape, Extent, Found, FoundPart, Key, KeyAction,
    KeyEvent, Line, Match, Modifiers, MouseAction, MouseButton, MouseEvent, MouseTracking, Moved, NewBlocks, Position, Progress, Query,
    Rgb, Size, State, Underline, Update,
};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    FromTerminalProcess, ListTerminals, ShowTerminal, StartTerminal, StopTerminal, TerminalClipboard, TerminalFileLink, TerminalInfo,
    TerminalInput, TerminalLook, TerminalOutput, TerminalSize, TerminalStarted, ToTerminalProcess,
};
use crate::wire;

messages! {
    StartTerminal = StartTerminal { project, folder, size, look, scrollback_bytes }
    ListTerminals = ListTerminals { project }
    TerminalInfo = TerminalInfo { id, project, folder, started_at, name, runs_program, title, limit_seconds, command }
    ShowTerminal = ShowTerminal { id }
    StopTerminal = StopTerminal { id }
    Extent = TerminalExtent { first, top, rows_above, end }
    Cursor = TerminalCursor { column, row, is_visible }
    Moved = TerminalLinesMoved { from, to, count }
    Update = TerminalUpdate { state, extent, cursor, skipped, moved, changes, found, blocks }
    NewBlocks = TerminalNewBlocks { from, blocks }
    Block = TerminalBlock { line, command, is_started, exit_code }
    Position = TerminalPosition { line, cell }
    Found = TerminalFound { query, is_invalid, parts, is_complete }
    FoundPart = TerminalFoundPart { lines, matches }
    Match = TerminalMatch { line, start, end }
    Query = TerminalQuery { number, text, is_case_sensitive, is_regex }
    MouseEvent = TerminalMouseEvent { action, button, column, row, modifiers }
}

wrapped! {
    Vec<TerminalInfo> = ListTerminalsAnswer { terminals }
}

choices! {
    TerminalStarted = StartTerminalAnswer in start_terminal_answer { Started(id), Failed(error), }
    ToTerminalProcess = ToTerminalProcess in to_terminal_process { Show, Stop, Input(input), }
    FromTerminalProcess = FromTerminalProcess in from_terminal_process { Info(info), Output(output), }
}

impl Field<wire::StopTerminalAnswer> for () {
    fn into_wire(self) -> wire::StopTerminalAnswer {
        wire::StopTerminalAnswer {}
    }

    fn from_wire(_: wire::StopTerminalAnswer) -> Result<Self, Unknown> {
        Ok(())
    }
}

values! {
    CursorShape = TerminalCursorShape { Block = Block, Underline = Underline, Bar = Bar, }
    MouseTracking = TerminalMouseTracking { None = None, Presses = Presses, Buttons = Buttons, Drags = Drags, Motion = Motion, }
    KeyAction = TerminalKeyAction { Press = Press, Release = Release, Repeat = Repeat, }
    MouseAction = TerminalMouseAction { Press = Press, Release = Release, Motion = Motion, }
    MouseButton = TerminalMouseButton { Left = Left, Right = Right, Middle = Middle, WheelUp = WheelUp, WheelDown = WheelDown, }
    TerminalClipboard = TerminalClipboard { Standard = Standard, Primary = Primary, }
}

impl Field<u32> for u16 {
    fn into_wire(self) -> u32 {
        self.into()
    }

    fn from_wire(wire: u32) -> Result<Self, Unknown> {
        wire.try_into().map_err(|_| NOT_KNOWN)
    }
}

impl Field<u32> for Modifiers {
    fn into_wire(self) -> u32 {
        self.bits().into()
    }

    fn from_wire(wire: u32) -> Result<Self, Unknown> {
        Ok(Self::from_bits(wire as u16))
    }
}

impl Field<Option<wire::TerminalLineRange>> for Range<u64> {
    fn into_wire(self) -> Option<wire::TerminalLineRange> {
        Some(range(self))
    }

    fn from_wire(wire: Option<wire::TerminalLineRange>) -> Result<Self, Unknown> {
        wire.map(|wire| wire.start..wire.end).ok_or(NOT_KNOWN)
    }
}

fn range(lines: Range<u64>) -> wire::TerminalLineRange {
    wire::TerminalLineRange { start: lines.start, end: lines.end }
}

impl Field<wire::TerminalLineRange> for Range<u64> {
    fn into_wire(self) -> wire::TerminalLineRange {
        range(self)
    }

    fn from_wire(wire: wire::TerminalLineRange) -> Result<Self, Unknown> {
        Ok(wire.start..wire.end)
    }
}

impl Field<wire::TerminalState> for State {
    fn into_wire(self) -> wire::TerminalState {
        wire::TerminalState {
            size: TerminalSize { screen: self.size, ..TerminalSize::default() }.into_wire(),
            is_alternate: self.is_alternate,
            title: self.title,
            progress: self.progress.map(Field::into_wire),
            cursor_shape: self.cursor.shape.into_wire(),
            cursor_blinks: self.cursor.blinks,
            mouse: self.mouse.into_wire(),
            wheel_is_arrows: self.wheel_is_arrows,
            hides_typing: self.hides_typing,
            runs_program: self.runs_program,
            name: self.name,
        }
    }

    fn from_wire(wire: wire::TerminalState) -> Result<Self, Unknown> {
        Ok(Self {
            size: read::<_, TerminalSize>(wire.size, "size")?.screen,
            is_alternate: wire.is_alternate,
            title: wire.title,
            progress: wire.progress.map(Field::from_wire).transpose()?,
            // Unknown values of a newer version have a usable default.
            cursor: CursorLook { shape: CursorShape::from_wire(wire.cursor_shape).unwrap_or_default(), blinks: wire.cursor_blinks },
            mouse: MouseTracking::from_wire(wire.mouse).unwrap_or_default(),
            wheel_is_arrows: wire.wheel_is_arrows,
            hides_typing: wire.hides_typing,
            runs_program: wire.runs_program,
            name: wire.name,
        })
    }
}

super::required!(State = TerminalState);

impl Field<wire::TerminalSize> for TerminalSize {
    fn into_wire(self) -> wire::TerminalSize {
        let Self { screen: Size { columns, rows }, cell: CellSize { width, height } } = self;
        wire::TerminalSize { columns: columns.into(), rows: rows.into(), cell_width: width, cell_height: height }
    }

    fn from_wire(wire: wire::TerminalSize) -> Result<Self, Unknown> {
        Ok(Self {
            screen: Size { columns: read(wire.columns, "columns")?, rows: read(wire.rows, "rows")? },
            cell: CellSize { width: wire.cell_width, height: wire.cell_height },
        })
    }
}

super::required!(TerminalSize = TerminalSize);

impl Field<wire::TerminalProgress> for Progress {
    fn into_wire(self) -> wire::TerminalProgress {
        use wire::TerminalProgressState as State;
        let (state, percent) = match self {
            Self::Normal(percent) => (State::Normal, percent),
            Self::Error(percent) => (State::Error, percent),
            Self::Paused(percent) => (State::Paused, percent),
            Self::Indeterminate => (State::Indeterminate, None),
        };
        wire::TerminalProgress { state: state.into(), percent: percent.map(u32::from) }
    }

    fn from_wire(wire: wire::TerminalProgress) -> Result<Self, Unknown> {
        use wire::TerminalProgressState as State;
        let percent = wire.percent.map(|percent| percent.min(100) as u8);
        Ok(match wire.state() {
            State::Normal => Self::Normal(percent),
            State::Error => Self::Error(percent),
            State::Paused => Self::Paused(percent),
            State::Indeterminate | State::Unspecified => Self::Indeterminate,
        })
    }
}

/// The ranges with the distance to the previous one and their length.
fn packed<T>(ranges: Vec<(Range<usize>, T)>) -> impl Iterator<Item = (u32, u32, T)> {
    let mut end = 0;
    ranges.into_iter().map(move |(range, value)| {
        let skip = range.start - end;
        end = range.end;
        (skip as u32, range.len() as u32, value)
    })
}

/// The reverse of `packed`, for a range at a time. `end` is that of the previous one.
fn unpacked(end: &mut usize, skip: u32, length: u32) -> Result<Range<usize>, Unknown> {
    let start = end.checked_add(skip as usize).ok_or(NOT_KNOWN)?;
    *end = start.checked_add(length as usize).ok_or(NOT_KNOWN)?;
    Ok(start..*end)
}

impl Field<wire::TerminalLineChange> for Change {
    fn into_wire(self) -> wire::TerminalLineChange {
        let Self { number, start, end, middle: Line { text, styles, links, cells, goes_on } } = self;
        let style = |(skip, length, style): (u32, u32, CellStyle)| wire::TerminalStyleRange {
            skip,
            length,
            foreground: packed_color(style.foreground),
            background: packed_color(style.background),
            underline_color: packed_color(style.underline_color),
            attributes: attributes(&style),
        };
        let cell = |(skip, length, run)| {
            let cluster_columns = match run {
                CellRun::Wide => 0,
                CellRun::Cluster { columns } => columns.into(),
            };
            wire::TerminalCellRange { skip, length, cluster_columns }
        };
        wire::TerminalLineChange {
            number,
            prefix: start as u32,
            suffix: end as u32,
            text,
            styles: packed(styles).map(style).collect(),
            links: packed(links).map(|(skip, length, url)| wire::TerminalLinkRange { skip, length, url }).collect(),
            cells: packed(cells).map(cell).collect(),
            goes_on,
        }
    }

    fn from_wire(wire: wire::TerminalLineChange) -> Result<Self, Unknown> {
        let (mut styles_end, mut links_end, mut cells_end) = (0, 0, 0);
        let style = |wire: wire::TerminalStyleRange| {
            let style = CellStyle {
                foreground: color(wire.foreground)?,
                background: color(wire.background)?,
                underline_color: color(wire.underline_color)?,
                ..styled(wire.attributes)
            };
            Ok((unpacked(&mut styles_end, wire.skip, wire.length)?, style))
        };
        let cell = |wire: wire::TerminalCellRange| {
            let run = match wire.cluster_columns {
                0 => CellRun::Wide,
                columns => CellRun::Cluster { columns: columns.min(2) as u8 },
            };
            Ok((unpacked(&mut cells_end, wire.skip, wire.length)?, run))
        };
        let link = |wire: wire::TerminalLinkRange| Ok((unpacked(&mut links_end, wire.skip, wire.length)?, wire.url));
        let middle = Line {
            text: wire.text,
            styles: wire.styles.into_iter().map(style).collect::<Result<_, Unknown>>()?,
            links: wire.links.into_iter().map(link).collect::<Result<_, Unknown>>()?,
            cells: wire.cells.into_iter().map(cell).collect::<Result<_, Unknown>>()?,
            goes_on: wire.goes_on,
        };
        // Everything that uses lines relies on this.
        if !middle.is_sound() {
            return Err(NOT_KNOWN);
        }
        Ok(Self { number: wire.number, start: wire.prefix as usize, end: wire.suffix as usize, middle })
    }
}

fn packed_color(color: Color) -> u32 {
    match color {
        Color::Default => 0,
        Color::Palette(index) => u32::from(index) + 1,
        Color::Rgb(color) => 0x100_0000 | packed_rgb(color),
    }
}

fn color(packed: u32) -> Result<Color, Unknown> {
    Ok(match packed {
        0 => Color::Default,
        1..=256 => Color::Palette((packed - 1) as u8),
        0x100_0000..=0x1ff_ffff => Color::Rgb(rgb(packed)),
        _ => return Err(NOT_KNOWN),
    })
}

fn packed_rgb(Rgb(red, green, blue): Rgb) -> u32 {
    u32::from_be_bytes([0, red, green, blue])
}

fn rgb(packed: u32) -> Rgb {
    let [_, red, green, blue] = packed.to_be_bytes();
    Rgb(red, green, blue)
}

const UNDERLINES: [Underline; 6] =
    [Underline::None, Underline::Single, Underline::Double, Underline::Curly, Underline::Dotted, Underline::Dashed];

fn attributes(style: &CellStyle) -> u32 {
    let flags = [style.bold, style.faint, style.italic, style.blink, style.inverse, style.hidden, style.strikethrough, style.overline];
    let flags = flags.into_iter().enumerate().map(|(bit, is_set)| u32::from(is_set) << bit).sum::<u32>();
    let underline = UNDERLINES.iter().position(|underline| *underline == style.underline).unwrap_or(0);
    flags | (underline as u32) << 8
}

fn styled(attributes: u32) -> CellStyle {
    let has = |bit: u32| attributes >> bit & 1 != 0;
    CellStyle {
        bold: has(0),
        faint: has(1),
        italic: has(2),
        blink: has(3),
        inverse: has(4),
        hidden: has(5),
        strikethrough: has(6),
        overline: has(7),
        // An unknown kind is a simple one.
        underline: UNDERLINES.get((attributes >> 8) as usize).copied().unwrap_or(Underline::Single),
        ..CellStyle::default()
    }
}

impl Field<wire::TerminalKeyEvent> for KeyEvent {
    fn into_wire(self) -> wire::TerminalKeyEvent {
        let Self { key, action, modifiers, consumed, text, unshifted, alt_types, is_composing } = self;
        wire::TerminalKeyEvent {
            key: key.name(),
            action: action.into_wire(),
            modifiers: modifiers.into_wire(),
            consumed_modifiers: consumed.into_wire(),
            text,
            unshifted: unshifted.map(u32::from),
            is_composing,
            alt_types,
        }
    }

    fn from_wire(wire: wire::TerminalKeyEvent) -> Result<Self, Unknown> {
        Ok(Self {
            key: Key::named(&wire.key),
            action: read(wire.action, "action")?,
            modifiers: Field::from_wire(wire.modifiers)?,
            consumed: Field::from_wire(wire.consumed_modifiers)?,
            text: wire.text,
            unshifted: wire.unshifted.and_then(char::from_u32),
            alt_types: wire.alt_types,
            is_composing: wire.is_composing,
        })
    }
}

impl Field<wire::TerminalLook> for TerminalLook {
    fn into_wire(self) -> wire::TerminalLook {
        let Colors { foreground, background, ansi, is_dark } = self.colors;
        wire::TerminalLook {
            foreground: packed_rgb(foreground),
            background: packed_rgb(background),
            ansi: ansi.into_iter().map(packed_rgb).collect(),
            is_dark,
            cursor_shape: self.cursor.shape.into_wire(),
            cursor_blinks: self.cursor.blinks,
        }
    }

    fn from_wire(wire: wire::TerminalLook) -> Result<Self, Unknown> {
        let ansi: Vec<_> = wire.ansi.iter().copied().map(rgb).collect();
        Ok(Self {
            colors: Colors {
                foreground: rgb(wire.foreground),
                background: rgb(wire.background),
                ansi: ansi.try_into().map_err(|_| Unknown("ansi"))?,
                is_dark: wire.is_dark,
            },
            cursor: CursorLook { shape: CursorShape::from_wire(wire.cursor_shape).unwrap_or_default(), blinks: wire.cursor_blinks },
        })
    }
}

super::required!(TerminalLook = TerminalLook);

impl Field<wire::TerminalInput> for TerminalInput {
    fn into_wire(self) -> wire::TerminalInput {
        use wire::terminal_input::Kind;
        let kind = match self {
            Self::Key(event) => Kind::Key(event.into_wire()),
            Self::Mouse(event) => Kind::Mouse(event.into_wire()),
            Self::Paste(text) => Kind::Paste(text),
            Self::Focus(has_focus) => Kind::Focus(has_focus),
            Self::Resize(size) => Kind::Resize(size.into_wire()),
            Self::Look(look) => Kind::Look(look.into_wire()),
            Self::WantLines(lines) => Kind::WantLines(range(lines)),
            Self::Updated => Kind::Updated(wire::Nothing {}),
            Self::Clear => Kind::Clear(wire::Nothing {}),
            Self::Search(query) => Kind::Search(query.into_wire()),
            Self::Rename(name) => Kind::Rename(name),
            Self::FindFiles { line, text } => Kind::FindFiles(wire::TerminalLineText { line, text }),
        };
        wire::TerminalInput { kind: Some(kind) }
    }

    fn from_wire(wire: wire::TerminalInput) -> Result<Self, Unknown> {
        use wire::terminal_input::Kind;
        Ok(match wire.kind.ok_or(NOT_KNOWN)? {
            Kind::Key(event) => Self::Key(Field::from_wire(event)?),
            Kind::Mouse(event) => Self::Mouse(Field::from_wire(event)?),
            Kind::Paste(text) => Self::Paste(text),
            Kind::Focus(has_focus) => Self::Focus(has_focus),
            Kind::Resize(size) => Self::Resize(Field::from_wire(size)?),
            Kind::Look(look) => Self::Look(Field::from_wire(look)?),
            Kind::WantLines(lines) => Self::WantLines(lines.start..lines.end),
            Kind::Updated(wire::Nothing {}) => Self::Updated,
            Kind::Clear(wire::Nothing {}) => Self::Clear,
            Kind::Search(query) => Self::Search(Field::from_wire(query)?),
            Kind::Rename(name) => Self::Rename(name),
            Kind::FindFiles(wire::TerminalLineText { line, text }) => Self::FindFiles { line, text },
        })
    }
}

impl Field<wire::TerminalOutput> for TerminalOutput {
    fn into_wire(self) -> wire::TerminalOutput {
        use wire::terminal_output::Kind;
        let kind = match self {
            Self::Update(update) => Kind::Update(update.into_wire()),
            Self::Bell => Kind::Bell(wire::Nothing {}),
            Self::Copy { clipboard, text } => Kind::Copy(wire::TerminalCopy { clipboard: clipboard.into_wire(), text }),
            Self::Exited(code) => Kind::Exited(wire::TerminalExit { code }),
            Self::Missing => Kind::Missing(wire::Nothing {}),
            Self::Files { line, links } => Kind::Files(wire::TerminalFileLinks { line, links: links.into_wire() }),
        };
        wire::TerminalOutput { kind: Some(kind) }
    }

    fn from_wire(wire: wire::TerminalOutput) -> Result<Self, Unknown> {
        use wire::terminal_output::Kind;
        Ok(match wire.kind.ok_or(NOT_KNOWN)? {
            Kind::Update(update) => Self::Update(Box::new(Field::from_wire(update)?)),
            Kind::Bell(wire::Nothing {}) => Self::Bell,
            Kind::Copy(copy) => Self::Copy { clipboard: read(copy.clipboard, "clipboard")?, text: copy.text },
            Kind::Exited(exit) => Self::Exited(exit.code),
            Kind::Missing(wire::Nothing {}) => Self::Missing,
            Kind::Files(files) => Self::Files { line: files.line, links: Field::from_wire(files.links)? },
        })
    }
}

impl Field<wire::TerminalFileLink> for TerminalFileLink {
    fn into_wire(self) -> wire::TerminalFileLink {
        let (line, column) = self.position.unwrap_or_default();
        wire::TerminalFileLink {
            start: self.range.start as u32,
            end: self.range.end as u32,
            path: Some(self.path.into_wire()),
            is_folder: self.is_folder,
            line,
            column,
        }
    }

    fn from_wire(wire: wire::TerminalFileLink) -> Result<Self, Unknown> {
        Ok(Self {
            range: wire.start as usize..wire.end as usize,
            path: read(wire.path, "path")?,
            is_folder: wire.is_folder,
            position: (wire.line > 0).then_some((wire.line, wire.column)),
        })
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use super::*;

    #[test]
    fn terminal_messages_arrive_as_they_were() {
        let mut line = Line::default();
        let style = CellStyle {
            foreground: Color::Palette(255),
            background: Color::Rgb(Rgb(0, 1, 2)),
            underline: Underline::Dashed,
            bold: true,
            overline: true,
            ..CellStyle::default()
        };
        line.push("a", 1, &CellStyle::default(), None);
        line.push("你", 2, &style, Some("https://example.com"));
        line.push("e\u{301}", 1, &CellStyle::default(), None);
        line.push("👩‍👧", 2, &style, None);
        let path = MachinePath::new("/a.rs").on_machine();
        let link = TerminalFileLink { range: 1..7, path, is_folder: true, position: Some((3, 4)) };
        let update = Update {
            state: Some(State {
                progress: Some(Progress::Paused(Some(3))),
                mouse: MouseTracking::Drags,
                title: "a".into(),
                ..State::default()
            }),
            extent: Some(Extent { first: 1, top: 1 << 40, rows_above: 3, end: 9 }),
            cursor: Some(Cursor::default()),
            skipped: Some(4..7),
            moved: vec![Moved { from: 1, to: 2, count: 3 }],
            changes: vec![
                Change { number: 0, start: 1, end: 2, middle: line },
                Change { number: 8, start: 0, end: 0, middle: Line::default() },
            ],
            blocks: Some(NewBlocks {
                from: 7,
                blocks: vec![
                    Block { line: 7, command: Some(Position { line: 8, cell: 20 }), is_started: true, exit_code: Some(-1) },
                    Block { line: 12, ..Block::default() },
                ],
            }),
            found: Some(Found {
                query: 3,
                is_invalid: true,
                parts: vec![FoundPart { lines: 4..9, matches: vec![Match { line: 5, start: 1, end: 7 }] }],
                is_complete: true,
            }),
        };
        for output in [
            TerminalOutput::Update(Box::new(update)),
            TerminalOutput::Update(Box::default()),
            TerminalOutput::Copy { clipboard: TerminalClipboard::Primary, text: None },
            TerminalOutput::Exited(Some(-1)),
            TerminalOutput::Files { line: 3, links: vec![link.clone(), TerminalFileLink { position: None, ..link }] },
        ] {
            assert_eq!(TerminalOutput::decoded(&output.clone().encoded()), Some(output));
        }

        let colors = Colors { foreground: Rgb(1, 2, 3), background: Rgb(255, 0, 9), ansi: [Rgb(7, 8, 9); 16], is_dark: true };
        let press = MouseEvent { action: MouseAction::Press, button: None, column: 3, row: 4, modifiers: Modifiers::ALT };
        for input in [
            TerminalInput::Key(KeyEvent { alt_types: true, ..KeyEvent::typed(Key::A, "a") }),
            TerminalInput::Mouse(press),
            TerminalInput::Resize(TerminalSize { screen: Size { columns: 80, rows: 24 }, cell: CellSize { width: 8, height: 16 } }),
            TerminalInput::Look(TerminalLook { colors, cursor: CursorLook { shape: CursorShape::Bar, blinks: true } }),
            TerminalInput::WantLines(3..5),
            TerminalInput::Search(Query { number: 1, text: "a".into(), is_case_sensitive: true, is_regex: false }),
            TerminalInput::Rename("build".into()),
            TerminalInput::FindFiles { line: 3, text: "a.rs:1".into() },
        ] {
            assert_eq!(TerminalInput::decoded(&input.clone().encoded()), Some(input));
        }
        assert!(Key::ALL.iter().all(|key| Key::named(&key.name()) == *key));
    }

    #[test]
    fn lines_with_wrong_ranges_are_refused() {
        let style = wire::TerminalStyleRange { skip: 1, length: 1, ..Default::default() };
        for (text, is_fine) in [("abc", true), ("a", false), ("äb", false)] {
            let change = wire::TerminalLineChange { text: text.into(), styles: vec![style], ..Default::default() };
            assert_eq!(Change::from_wire(change).is_ok(), is_fine, "{text}");
        }
    }
}
