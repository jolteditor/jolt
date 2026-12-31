//! Compares the bytes of the updates with those of the output they come from: `update_sizes RECORDING [DELAY]`, with the round trip of the
//! connection in milliseconds. A recording has the time in microseconds and the length of each output, both as 8 bytes, little endian,
//! and then the output.

use std::time::Instant;

use jolt_emulator::{Contents, Emulator, Options};
use jolt_protocol::TerminalOutput;
use jolt_terminal::{CellSize, Shown, Size, Viewer};

const INTERVAL: u64 = 20_000;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let recording = std::fs::read(arguments.next().expect("a recording")).expect("a file");
    let delay = arguments.next().map_or(0, |delay| delay.parse::<u64>().expect("milliseconds")) * 1000;
    let mut outputs = Vec::new();
    let mut rest = &recording[..];
    while let Some((head, after)) = rest.split_at_checked(16) {
        let number = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().expect("8 bytes"));
        let (output, after) = after.split_at(number(8) as usize);
        outputs.push((number(0), output));
        rest = after;
    }
    let size = Size { columns: 120, rows: 40 };
    let options = Options { size, cell: CellSize::default(), history_bytes: 10 << 20, term: "xterm-256color".into() };
    let mut contents = Contents::new(Emulator::new(&options).expect("an emulator"));
    let (mut viewer, mut shown) = (Viewer::default(), Shown::default());
    let (mut count, mut sent, mut most, mut emulating, mut comparing) = (0, 0, 0, 0, 0);
    let mut next = 0;
    let end = outputs.last().map_or(0, |(at, _)| *at) + 2_000_000;
    let mut outputs = outputs.into_iter().peekable();
    let mut raw = 0;
    for now in (0..end).step_by(1000) {
        let start = Instant::now();
        while let Some((_, output)) = outputs.next_if(|(at, _)| *at <= now) {
            raw += output.len();
            contents.write(output);
        }
        emulating += start.elapsed().as_micros();
        if now < next || contents.modes().holds_screen {
            continue;
        }
        let start = Instant::now();
        let screen = contents.screen();
        let update = viewer.update(&screen, |lines| contents.read(lines));
        if update.is_empty() {
            continue;
        }
        let bytes = TerminalOutput::Update(Box::new(update)).encoded();
        comparing += start.elapsed().as_micros();
        let Some(TerminalOutput::Update(update)) = TerminalOutput::decoded(&bytes) else { panic!("an update") };
        shown.apply(*update).expect("an update that fits");
        count += 1;
        sent += bytes.len();
        most = most.max(bytes.len());
        next = now + INTERVAL.max(delay);
    }
    println!(
        "{raw:>10} bytes of output, {sent:>8} in {count:>4} updates, largest {most:>6}, emulator {:>4} ms, updates {:>4} ms",
        emulating / 1000,
        comparing / 1000
    );
}
