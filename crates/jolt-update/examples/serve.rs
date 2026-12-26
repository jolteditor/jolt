//! Offers a package as an update, to try one by hand:
//! `cargo run -p jolt-update --example serve -- 0.2.0 Jolt.tar.gz [NOTES.md]` tells the variables to start a development build with
//! (`debug-port`), whose debug port then takes the command `update`. With `JOLT_SERVE_HOLD` set to a path, half of the package
//! comes as long as there is a file.

#[path = "../tests/support/mod.rs"]
mod support;

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let (version, package, notes) = match &*arguments {
        [version, package] => (version, package, "New things".to_owned()),
        [version, package, notes] => (version, package, std::fs::read_to_string(notes).expect("cannot read the notes")),
        _ => panic!("expected VERSION PACKAGE [NOTES]"),
    };
    let (server, key) = (support::Server::start(), support::key());
    server.offer_with_notes(version, &std::fs::read(package).expect("cannot read the package"), &notes, &key);
    let source = server.source(&[&key]);
    println!("JOLT_UPDATE_FEED={}\nJOLT_UPDATE_KEY={}", source.feed, source.keys[0]);
    loop {
        std::thread::park();
    }
}
