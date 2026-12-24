//! Rust, through rust-analyzer.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::{Arch, Os, Platform};

const RUST_ANALYZER: &str = "rust-analyzer";

/// The most workspaces to load: each one costs rust-analyzer time and memory.
const MAX_WORKSPACES: usize = 20;
/// How many symbols a search finds, more than which nobody looks through.
const MAX_SYMBOLS: usize = 1000;

struct Rust;

/// A `Cargo.toml`. rust-analyzer by itself loads only the one in the project's folder, or those one
/// folder down, so files of other workspaces would get no answers.
struct Manifest {
    /// The names of the folders it is in.
    folder: Vec<String>,
    /// The folders its `[workspace]` leaves out, if it has one.
    workspace: Option<Vec<Vec<String>>>,
    /// Whether it names its workspace itself (`package.workspace`).
    has_parent: bool,
}

impl Manifest {
    fn read(path: String) -> Option<Self> {
        let folder = names(path.strip_suffix("Cargo.toml")?);
        // Cargo's output has copies of packages.
        if folder.iter().any(|name| name == "target") {
            return None;
        }
        let table: toml::Table = host::read_file(&path)?.parse().ok()?;
        let workspace = table.get("workspace").map(|workspace| {
            let excluded = workspace.get("exclude").and_then(|exclude| exclude.as_array());
            excluded.into_iter().flatten().filter_map(|path| Some([folder.clone(), names(path.as_str()?)].concat())).collect()
        });
        let has_parent = table.get("package").is_some_and(|package| package.get("workspace").is_some());
        Some(Self { folder, workspace, has_parent })
    }

    /// Cargo's rule: a package belongs to the nearest workspace above it that doesn't exclude it.
    fn is_root(&self, manifests: &[Self]) -> bool {
        let has_member = |manifest: &Self| {
            let Some(excluded) = &manifest.workspace else { return false };
            self.folder.starts_with(&manifest.folder) && !excluded.iter().any(|folder| self.folder.starts_with(folder))
        };
        self.workspace.is_some() || !self.has_parent && !manifests.iter().any(has_member)
    }

    fn path(&self) -> String {
        self.folder.iter().map(|name| format!("{name}/")).chain(["Cargo.toml".into()]).collect()
    }
}

fn names(path: &str) -> Vec<String> {
    path.split('/').filter(|name| !name.is_empty() && *name != ".").map(String::from).collect()
}

export!(Rust);

impl Guest for Rust {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: RUST_ANALYZER.into(),
            name: RUST_ANALYZER.into(),
            installed_as: None,
            languages: "Rust".into(),
            file_patterns: vec!["*.rs".into()],
            documentation_layout: DocumentationLayout::PathAndSignature,
            // `cargo check` and `cargo clippy`.
            saved_text_sources: vec!["rustc".into(), "clippy".into()],
            check_progress: Some("rust-analyzer/flycheck/".into()),
            // The `;` after `let a = 1`, and the indent of a line that starts with `.`.
            formats_on_typing: true,
            // They are all `refactor.extract`.
            switches_source_and_header: false,
            action_kinds: ["variable", "constant", "function"]
                .map(|kind| (format!("extract_{kind}:"), format!("refactor.extract.{kind}")))
                .to_vec(),
        }]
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
        let mut manifests: Vec<Manifest> = host::find_files("Cargo.toml").into_iter().filter_map(Manifest::read).collect();
        manifests.sort_by(|a, b| (a.folder.len(), &a.folder).cmp(&(b.folder.len(), &b.folder)));
        let mut roots: Vec<String> = manifests.iter().filter(|manifest| manifest.is_root(&manifests)).map(Manifest::path).collect();
        if roots.len() > MAX_WORKSPACES {
            host::log(&format!("only the first {MAX_WORKSPACES} of {} Cargo workspaces are loaded", roots.len()));
            roots.truncate(MAX_WORKSPACES);
        }
        // All that has a name is wanted at once, where it is declared and not where it is passed on.
        let search = serde_json::json!({ "limit": MAX_SYMBOLS, "excludeImports": true });
        let mut options = serde_json::json!({ "workspace": { "symbol": { "search": search } } });
        if !roots.is_empty() {
            options["linkedProjects"] = roots.into();
        }
        Some(options.to_string())
    }

    fn configuration(_server: String) -> Option<String> {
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
