//! JavaScript and TypeScript, through the language server that TypeScript has itself since version 7.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::Os;

const TYPESCRIPT: &str = "typescript";
/// Older versions have only a server with a protocol of its own.
const FIRST_VERSION: u32 = 7;

struct TypeScript;

export!(TypeScript);

fn command(program: &str, args: &[&str]) -> Command {
    Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(), env: Vec::new() }
}

/// The first number of what `tsc --version` writes, such as `Version 7.1.2`.
fn major_version(output: &str) -> Option<u32> {
    output.trim().strip_prefix("Version ")?.split('.').next()?.parse().ok()
}

/// Whether the program is there and has the server.
fn has_server(program: &str) -> bool {
    let version = host::output(&command(program, &["--version"])).as_deref().and_then(major_version);
    if let Some(version) = version.filter(|version| *version < FIRST_VERSION) {
        host::log(&format!("{program} is TypeScript {version}, whose language server only TypeScript's own editor support can use"));
    }
    version.is_some_and(|version| version >= FIRST_VERSION)
}

impl Guest for TypeScript {
    fn servers() -> Vec<Server> {
        vec![Server {
            id: TYPESCRIPT.into(),
            name: "TypeScript".into(),
            installed_as: Some(format!("TypeScript {FIRST_VERSION}")),
            languages: "JavaScript and TypeScript".into(),
            file_patterns: ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"].map(|extension| format!("*.{extension}")).to_vec(),
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        }]
    }

    fn locate(server: String) -> ServerSource {
        if server != TYPESCRIPT {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        }
        // The project's own is the version that it is written for.
        let own = host::project_folder().map(|project| {
            let suffix = if host::current_platform().os == Os::Windows { ".cmd" } else { "" };
            format!("{project}/node_modules/.bin/tsc{suffix}")
        });
        if let Some(program) = own.into_iter().chain(host::which("tsc")).find(|program| has_server(program)) {
            return ServerSource::Installed(command(&program, &["--lsp", "--stdio"]));
        }
        match host::which("npm") {
            Some(npm) => ServerSource::Install(command(&npm, &["install", "--global", "typescript@latest"])),
            None => ServerSource::Unavailable(
                "It comes with TypeScript 7 or newer, which npm installs. Get Node.js, which has npm, from nodejs.org first.".into(),
            ),
        }
    }

    fn initialization_options(_server: String) -> Option<String> {
        // The command of its code lenses, which it leaves to the editor to name.
        Some(serde_json::json!({ "codeLensShowLocationsCommandName": "editor.action.showReferences" }).to_string())
    }

    fn configuration(_server: String) -> Option<String> {
        // All of these are off by default. On are those that say something new, as in the other languages. Left out are the names
        // of parameters that get more than a literal, what functions return, as every `=>` would have both, and the types of
        // properties, which mostly repeat the value.
        let on = serde_json::json!({ "enabled": true });
        let hints = serde_json::json!({
            "parameterNames": { "enabled": "literals" },
            "parameterTypes": on,
            "variableTypes": on,
            "enumMemberValues": on,
        });
        let implementations = serde_json::json!({ "enabled": true, "showOnInterfaceMethods": true });
        let settings = serde_json::json!({ "inlayHints": hints, "referencesCodeLens": on, "implementationsCodeLens": implementations });
        Some(serde_json::json!({ "js/ts": settings }).to_string())
    }
}
