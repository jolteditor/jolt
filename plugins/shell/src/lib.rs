//! Shell scripts, through bash-language-server. It uses ShellCheck and shfmt when they are installed.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;

const SERVER: &str = "bash-language-server";

struct Shell;

export!(Shell);

impl Guest for Shell {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: SERVER.into(),
            name: "bash-language-server".into(),
            installed_as: None,
            languages: "shell script".into(),
            file_patterns: ["*.sh", "*.bash", ".bashrc", ".bash_profile", ".bash_aliases", ".bash_login", ".bash_logout", ".profile"]
                .map(String::from)
                .to_vec(),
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
            Some(program) => ServerSource::Installed(Command { program, args: vec!["start".into()], env: Vec::new() }),
            None => ServerSource::Npm(SERVER.into()),
        }
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }

    fn configuration(_server: String) -> Option<String> {
        // It has a default for each setting that is left out, but not for the whole section.
        Some(serde_json::json!({ "bashIde": {} }).to_string())
    }
}
