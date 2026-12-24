//! YAML, through yaml-language-server.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;

const SERVER: &str = "yaml-language-server";

struct Yaml;

export!(Yaml);

impl Guest for Yaml {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: SERVER.into(),
            name: "yaml-language-server".into(),
            installed_as: None,
            languages: "YAML".into(),
            file_patterns: ["*.yaml", "*.yml"].map(String::from).to_vec(),
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        }]
    }

    fn locate(server: String) -> ServerSource {
        if server != SERVER {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        match host::which(SERVER) {
            Some(program) => ServerSource::Installed(Command { program, args: vec!["--stdio".into()], env: Vec::new() }),
            None => ServerSource::Npm(SERVER.into()),
        }
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }

    fn configuration(_server: String) -> Option<String> {
        // It finds the schemas of files such as GitHub's workflows in the catalog of schemastore.org.
        let on = serde_json::json!({ "enable": true });
        let yaml = serde_json::json!({ "schemaStore": on, "format": on, "validate": true, "hover": true, "completion": true });
        Some(serde_json::json!({ "yaml": yaml }).to_string())
    }
}
