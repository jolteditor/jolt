//! A Jolt that ends before it shows a window, for test_update.py. `JOLT_VERSION=0.0.3 rustc packaging/broken.rs`

fn main() {
    if std::env::args().nth(1).as_deref() != Some("--version") {
        std::process::exit(1);
    }
    println!("Jolt {}", env!("JOLT_VERSION"));
}
