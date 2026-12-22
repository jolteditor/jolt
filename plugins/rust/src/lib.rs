//! Rust, through rust-analyzer.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::{Arch, Os, Platform};

const RUST_ANALYZER: &str = "rust-analyzer";

struct Rust;

export!(Rust);

impl Guest for Rust {
    fn servers() -> Vec<Server> {
        vec![Server { id: RUST_ANALYZER.into(), name: RUST_ANALYZER.into(), file_patterns: vec!["*.rs".into()] }]
    }

    fn locate(server: String) -> ServerSource {
        if server != RUST_ANALYZER {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        if let Some(program) = host::which(RUST_ANALYZER) {
            // rustup puts a proxy on the `PATH` even when the component is not installed. The proxy
            // may also install the project's toolchain, which a check must not do.
            let probe =
                Command { program: program.clone(), args: vec!["--version".into()], env: vec![("RUSTUP_AUTO_INSTALL".into(), "0".into())] };
            if host::probe(&probe) {
                return ServerSource::Installed(Command { program, args: Vec::new(), env: Vec::new() });
            }
            host::log(&format!("{program} does not run"));
        }
        // rustup's rust-analyzer fits the project's toolchain.
        if let Some(program) = host::which("rustup") {
            let args = ["component", "add", RUST_ANALYZER].map(String::from).to_vec();
            return ServerSource::Install(Command { program, args, env: Vec::new() });
        }
        ServerSource::Download(Download { url: release_url(host::current_platform()), executable: RUST_ANALYZER.into() })
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }
}

fn release_url(platform: Platform) -> String {
    let arch = match platform.arch {
        Arch::Aarch64 => "aarch64",
        Arch::X8664 => "x86_64",
    };
    let file = match platform.os {
        Os::Macos => "apple-darwin.gz",
        Os::Linux => "unknown-linux-gnu.gz",
        Os::Windows => "pc-windows-msvc.zip",
    };
    format!("https://github.com/rust-lang/rust-analyzer/releases/latest/download/rust-analyzer-{arch}-{file}")
}
