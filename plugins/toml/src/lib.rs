//! TOML, through Tombi, which knows the schemas of files such as `Cargo.toml` and `pyproject.toml`.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;

const TOMBI: &str = "tombi";

struct Toml;

export!(Toml);

impl Guest for Toml {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: TOMBI.into(),
            name: "Tombi".into(),
            installed_as: None,
            languages: "TOML".into(),
            file_patterns: ["*.toml"].map(String::from).to_vec(),
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        }]
    }

    fn locate(server: String) -> ServerSource {
        if server != TOMBI {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        match host::which(TOMBI) {
            Some(program) => ServerSource::Installed(Command { program, args: vec!["lsp".into()], env: Vec::new() }),
            None => ServerSource::Npm(TOMBI.into()),
        }
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }

    fn configuration(_server: String) -> Option<String> {
        None
    }
}
