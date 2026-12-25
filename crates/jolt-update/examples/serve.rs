//! Offers a package as an update, to try one by hand:
//! `cargo run -p jolt-update --example serve -- 0.2.0 Jolt.tar.gz` tells the variables to start a development build with
//! (`debug-port`), whose debug port then takes the command `update`.

#[path = "../tests/support/mod.rs"]
mod support;

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [version, package] = &*arguments else { panic!("expected VERSION PACKAGE") };
    let (server, key) = (support::Server::start(), support::key());
    server.offer(version, &std::fs::read(package).expect("cannot read the package"), &key);
    let source = server.source(&[&key]);
    println!("JOLT_UPDATE_FEED={}\nJOLT_UPDATE_KEY={}", source.feed, source.keys[0]);
    loop {
        std::thread::park();
    }
}
