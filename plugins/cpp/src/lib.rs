//! C and C++, through clangd.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::Os;

const CLANGD: &str = "clangd";
/// The versions that Linux distributions may only have under a name like `clangd-19`, the newest first.
const NAMED_VERSIONS: std::ops::RangeInclusive<u32> = 14..=30;
/// The placeholder that macOS has for programs of Apple's developer tools. Without those it asks to install them.
const APPLE_PLACEHOLDER: &str = "/usr/bin/clangd";

struct Cpp;

export!(Cpp);

fn command(program: &str, args: &[&str]) -> Command {
    Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(), env: Vec::new() }
}

fn runs(program: &str) -> bool {
    let has_tools = || host::probe(&command("/usr/bin/xcode-select", &["--print-path"]));
    (program != APPLE_PLACEHOLDER || has_tools()) && host::probe(&command(program, &["--version"]))
}

impl Guest for Cpp {
    fn servers() -> Vec<Server> {
        let extensions = ["c", "h", "cc", "cpp", "cxx", "c++", "hh", "hpp", "hxx", "h++", "inl", "ipp", "tpp", "cppm", "ixx"];
        vec![Server {
            id: CLANGD.into(),
            name: CLANGD.into(),
            installed_as: None,
            languages: "C and C++".into(),
            file_patterns: extensions.map(|extension| format!("*.{extension}")).to_vec(),
            documentation_layout: DocumentationLayout::SignatureLast,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: true,
            action_kinds: Vec::new(),
        }]
    }

    fn locate(server: String) -> ServerSource {
        if server != CLANGD {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        let named = NAMED_VERSIONS.rev().map(|version| format!("{CLANGD}-{version}"));
        let mut found = std::iter::once(CLANGD.to_owned()).chain(named).filter_map(|name| host::which(&name));
        if let Some(program) = found.find(|program| runs(program)) {
            // It would put a dot before the names of suggestions that add an `#include`.
            return ServerSource::Installed(command(&program, &["--header-insertion-decorators=0", "--log=error"]));
        }
        if host::current_platform().os == Os::Macos {
            return ServerSource::Unavailable(
                "It comes with Apple's command line tools. Run “xcode-select --install” in a terminal, then open the project again.".into(),
            );
        }
        ServerSource::Download(Download { url: "https://github.com/clangd/clangd/releases/latest".into(), executable: CLANGD.into() })
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }

    fn configuration(_server: String) -> Option<String> {
        None
    }
}
