//! Go, through gopls.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::Os;

const GOPLS: &str = "gopls";

struct Go;

export!(Go);

fn command(program: &str, args: &[&str]) -> Command {
    Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(), env: Vec::new() }
}

/// Where `go install` puts programs, which often isn't on the `PATH`.
fn install_folder(go: &str) -> Option<String> {
    // Without its own setting, the first of the `GOPATH`'s folders counts.
    let output = host::output(&command(go, &["env", "GOBIN", "GOPATH"]))?;
    let mut lines = output.lines().map(str::trim);
    let (own, path) = (lines.next()?, lines.next().unwrap_or_default());
    if !own.is_empty() {
        return Some(own.into());
    }
    let first = path.split(if host::current_platform().os == Os::Windows { ';' } else { ':' }).next()?;
    (!first.is_empty()).then(|| format!("{first}/bin"))
}

impl Guest for Go {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: GOPLS.into(),
            name: GOPLS.into(),
            installed_as: None,
            languages: "Go".into(),
            file_patterns: vec!["*.go".into(), "go.mod".into(), "go.work".into()],
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        }]
    }

    fn locate(server: String) -> ServerSource {
        if server != GOPLS {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        let runs = |program: &str| host::probe(&command(program, &["version"]));
        if let Some(program) = host::which(GOPLS).filter(|program| runs(program)) {
            return ServerSource::Installed(command(&program, &[]));
        }
        let Some(go) = host::which("go") else {
            return ServerSource::Unavailable(
                "It is built and run with Go, which is not on your PATH. Get Go from go.dev/dl first.".into(),
            );
        };
        let suffix = if host::current_platform().os == Os::Windows { ".exe" } else { "" };
        let installed = install_folder(&go).map(|folder| format!("{folder}/{GOPLS}{suffix}"));
        match installed.filter(|program| runs(program)) {
            Some(program) => ServerSource::Installed(command(&program, &[])),
            None => ServerSource::Install(command(&go, &["install", "golang.org/x/tools/gopls@latest"])),
        }
    }

    fn initialization_options(_server: String) -> Option<String> {
        // gopls says what names are only if asked to.
        // Its hints are all off by default: those on are the names of parameters and what it works out by itself, not what
        // the line tells anyway.
        let hints = serde_json::json!({ "parameterNames": true, "constantValues": true, "functionTypeParameters": true });
        Some(serde_json::json!({ "semanticTokens": true, "hints": hints }).to_string())
    }

    fn configuration(_server: String) -> Option<String> {
        None
    }
}
