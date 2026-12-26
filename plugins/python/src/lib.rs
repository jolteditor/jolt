//! Python, through ty for types and Ruff for style and formatting. Both check the text as it is typed.

wit_bindgen::generate!({ world: "language-plugin", path: "../../crates/jolt-plugins/wit" });

use jolt::plugin::host;
use jolt::plugin::types::Os;

/// ty first: the first server that can do something does it, and it knows more about names.
const SERVERS: [&str; 2] = ["ty", "ruff"];

struct Python;

export!(Python);

fn command(program: &str, args: &[&str]) -> Command {
    Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(), env: Vec::new() }
}

fn is_windows() -> bool {
    host::current_platform().os == Os::Windows
}

/// Where the program may be: the project's own environment has the version that the project wants.
fn places(name: &str) -> impl Iterator<Item = String> {
    let environment = host::project_folder().map(|project| {
        let programs = if is_windows() { "Scripts" } else { "bin" };
        format!("{project}/.venv/{programs}")
    });
    // Where installers put programs, which often isn't on the `PATH`.
    let installed = |installer: &'static str, args: &'static [&'static str]| {
        let folder = host::output(&command(&host::which(installer)?, args))?.trim().to_owned();
        (!folder.is_empty()).then_some(folder)
    };
    let file = format!("{name}{}", if is_windows() { ".exe" } else { "" });
    let in_folder = move |folder: String| format!("{folder}/{file}");
    let own = environment.map(in_folder.clone());
    let on_path = std::iter::once_with({
        let name = name.to_owned();
        move || host::which(&name)
    });
    let with_uv = std::iter::once_with(move || installed("uv", &["tool", "dir", "--bin"]));
    let with_pipx = std::iter::once_with(move || installed("pipx", &["environment", "--value", "PIPX_BIN_DIR"]));
    own.into_iter().chain(on_path.flatten()).chain(with_uv.chain(with_pipx).flatten().map(in_folder))
}

impl Guest for Python {
    fn servers() -> Vec<Server> {
        let server = |name: &str| Server {
            id: name.into(),
            name: name.into(),
            installed_as: None,
            languages: "Python".into(),
            file_patterns: vec!["*.py".into(), "*.pyi".into()],
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        };
        SERVERS.map(server).to_vec()
    }

    fn locate(server: String) -> ServerSource {
        let Some(name) = SERVERS.into_iter().find(|name| *name == server) else {
            return ServerSource::Unavailable(format!("unknown server {server}"));
        };
        if let Some(program) = places(name).find(|program| host::probe(&command(program, &["--version"]))) {
            return ServerSource::Installed(command(&program, &["server"]));
        }
        let installers: [(&str, &[&str]); 3] = [("uv", &["tool", "install"]), ("pipx", &["install"]), ("brew", &["install"])];
        let install = installers.into_iter().find_map(|(installer, args)| {
            let program = host::which(installer)?;
            Some(ServerSource::Install(command(&program, &[args, &[name]].concat())))
        });
        install.unwrap_or_else(|| {
            ServerSource::Unavailable(format!(
                "Install {name} into the project's .venv folder with pip, or get uv from docs.astral.sh/uv, with which Jolt can install it."
            ))
        })
    }

    fn initialization_options(_server: String) -> Option<String> {
        None
    }

    fn configuration(server: String) -> Option<String> {
        // Off by default. Jolt leaves them out again if its own setting says so.
        let ty = r#"{ "ty": { "completions": { "completeFunctionParentheses": true } } }"#;
        (server == "ty").then(|| ty.into())
    }
}
