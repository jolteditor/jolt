//! Runs Jolt's plugins: WebAssembly components that add the language support that LSP doesn't cover,
//! such as finding a language server. The interface is `wit/plugin.wit`, the plugins are in `plugins/`.
//!
//! A plugin reaches only what the `host` interface gives it. It keeps no state: each call gets a
//! fresh instance.

mod host;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::error::Context as _;
use wasmtime::{Engine, Store};

pub use bindings::jolt::plugin::types::{Command, Download};
pub use bindings::{DocumentationLayout, Server, ServerSource};
use host::Host;

mod bindings {
    wasmtime::component::bindgen!({ world: "language-plugin", path: "wit" });
}

include!("config.rs");
include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

/// Far more than a call needs: it only has to stop endless loops.
const FUEL: u64 = 1_000_000_000;
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

/// A project that the user trusts, as plugins see it.
#[derive(Clone)]
pub struct Project {
    pub root: PathBuf,
    /// The files of the project with a name, without excluded ones.
    pub find_files: Arc<dyn Fn(&str) -> Vec<PathBuf> + Send + Sync>,
}

pub struct Plugin {
    name: &'static str,
    engine: Engine,
    component: Component,
    linker: Linker<Host>,
    servers: Vec<Server>,
}

/// The plugins that come with Jolt. The first call loads them. One that fails to load is logged and
/// left out.
pub fn bundled() -> &'static [Plugin] {
    static PLUGINS: OnceLock<Vec<Plugin>> = OnceLock::new();
    PLUGINS.get_or_init(|| {
        let engine = match Engine::new(&engine_config()) {
            Ok(engine) => engine,
            Err(error) => {
                log::error!("Plugins can't run here: {error:#}");
                return Vec::new();
            }
        };
        let load = |&(name, code): &(&'static str, &[u8])| {
            Plugin::load(&engine, name, code).inspect_err(|error| log::error!("Plugin {name} failed to load: {error:#}")).ok()
        };
        BUNDLED.iter().filter_map(load).collect()
    })
}

impl Plugin {
    fn load(engine: &Engine, name: &'static str, code: &[u8]) -> Result<Self> {
        // SAFETY: `build.rs` made this machine code with wasmtime, and it is part of the executable.
        let component = unsafe { Component::deserialize(engine, code) }?;
        let mut linker = Linker::new(engine);
        bindings::LanguagePlugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |host: &mut Host| host)?;
        let mut plugin = Self { name, engine: engine.clone(), component, linker, servers: Vec::new() };
        plugin.servers = plugin.call(None, |instance, store| instance.call_servers(store))?;
        Ok(plugin)
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The language servers this plugin knows. A file may have several.
    pub fn servers(&self) -> &[Server] {
        &self.servers
    }

    /// Finds a server for the project in `root`. This may run programs in the project and wait for
    /// them, so call it in the background, and only for a project the user trusts. An npm package comes back as the command that
    /// installs it.
    pub fn locate(&self, server: &str, project: &Project) -> Result<ServerSource> {
        let source = self.call(Some(project), |instance, store| instance.call_locate(store, server))?;
        Ok(match source {
            ServerSource::Npm(package) => match host::which("npm") {
                Some(npm) => ServerSource::Install(Command {
                    program: npm,
                    args: ["install", "--global", &package].map(String::from).to_vec(),
                    env: Vec::new(),
                }),
                None => ServerSource::Unavailable(format!(
                    "npm installs it, as {package}. Get Node.js, which has npm, from nodejs.org first, then open the project again."
                )),
            },
            source => source,
        })
    }

    /// The JSON for LSP's `initializationOptions`. This looks through the project's files, so call it
    /// in the background.
    pub fn initialization_options(&self, server: &str, project: &Project) -> Result<Option<String>> {
        self.call(Some(project), |instance, store| instance.call_initialization_options(store, server))
    }

    /// The JSON object with the server's settings, by their sections (`LspClientDescriptor.getWorkspaceConfiguration`). Call it
    /// in the background.
    pub fn configuration(&self, server: &str, project: &Project) -> Result<Option<String>> {
        self.call(Some(project), |instance, store| instance.call_configuration(store, server))
    }

    /// Without a `project`, the plugin can't run programs or see files.
    fn call<T>(
        &self,
        project: Option<&Project>,
        function: impl FnOnce(&bindings::LanguagePlugin, &mut Store<Host>) -> wasmtime::Result<T>,
    ) -> Result<T> {
        let mut store = Store::new(&self.engine, Host::new(self.name, project.cloned(), MEMORY_LIMIT));
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL)?;
        let instance = bindings::LanguagePlugin::instantiate(&mut store, &self.component, &self.linker)?;
        Ok(function(&instance, &mut store).with_context(|| format!("plugin {}", self.name))?)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn bundled_plugins_load() {
        assert_eq!(bundled().len(), BUNDLED.len());
        assert_eq!(
            bundled().iter().map(Plugin::name).collect::<Vec<_>>(),
            ["cpp", "go", "python", "rust", "shell", "toml", "typescript", "web", "yaml"]
        );
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let [server] = rust.servers() else { panic!("{:?}", rust.servers()) };
        assert_eq!(server.id, "rust-analyzer");
        assert_eq!(server.file_patterns, ["*.rs"]);
        assert_eq!(server.documentation_layout, DocumentationLayout::PathAndSignature);
    }

    #[test]
    fn go_plugin() {
        let go = bundled().iter().find(|plugin| plugin.name() == "go").unwrap();
        let patterns: Vec<_> = go.servers().iter().flat_map(|server| server.file_patterns.clone()).collect();
        assert_eq!(patterns, ["*.go", "go.mod", "go.work"]);
        let project = Project { root: "/no/such/folder".into(), find_files: Arc::new(|_| Vec::new()) };
        let options = go.initialization_options("gopls", &project).unwrap().unwrap();
        assert!(options.contains(r#""semanticTokens":true"#) && options.contains(r#""parameterNames":true"#), "{options}");
        assert!(matches!(go.locate("other", &project).unwrap(), ServerSource::Unavailable(_)));
    }

    #[test]
    fn plugins_with_servers_from_npm() {
        let project = Project { root: "/no/such/folder".into(), find_files: Arc::new(|_| Vec::new()) };
        for (name, count) in [("web", 3), ("yaml", 1), ("shell", 1), ("toml", 1), ("typescript", 1)] {
            let plugin = bundled().iter().find(|plugin| plugin.name() == name).unwrap();
            assert_eq!(plugin.servers().len(), count);
            for server in plugin.servers() {
                match plugin.locate(&server.id, &project).unwrap() {
                    ServerSource::Install(command) => assert_eq!(command.args[..2], ["install", "--global"]),
                    ServerSource::Installed(_) | ServerSource::Unavailable(_) => {}
                    other => panic!("{other:?}"),
                }
                for json in [plugin.initialization_options(&server.id, &project), plugin.configuration(&server.id, &project)] {
                    assert!(json.unwrap().is_none_or(|json| json.starts_with('{') && json.ends_with('}')));
                }
            }
        }
    }

    #[test]
    fn cpp_plugin() {
        let cpp = bundled().iter().find(|plugin| plugin.name() == "cpp").unwrap();
        let [server] = cpp.servers() else { panic!("{:?}", cpp.servers()) };
        assert!(server.switches_source_and_header && server.file_patterns.iter().any(|pattern| pattern == "*.h"));
        assert_eq!(server.documentation_layout, DocumentationLayout::SignatureLast);
        let project = Project { root: "/no/such/folder".into(), find_files: Arc::new(|_| Vec::new()) };
        if let ServerSource::Installed(command) = cpp.locate("clangd", &project).unwrap() {
            assert!(command.args.iter().any(|arg| arg == "--header-insertion-decorators=0"));
        }
    }

    /// Runs `check` with a new project that has this program.
    #[cfg(unix)]
    fn with_program(path: &str, script: &str, check: impl FnOnce(&Project, &str)) {
        use std::os::unix::fs::PermissionsExt;
        static LAST: AtomicUsize = AtomicUsize::new(0);
        let name = format!("jolt-programs-{}-{}", std::process::id(), LAST.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        let program = root.join(path);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        check(&Project { root: root.clone(), find_files: Arc::new(|_| Vec::new()) }, program.to_str().unwrap());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn typescript_needs_a_version_with_the_server() {
        let typescript = bundled().iter().find(|plugin| plugin.name() == "typescript").unwrap();
        let locate = |project: &Project| typescript.locate("typescript", project).unwrap();
        with_program("node_modules/.bin/tsc", "echo Version 7.1.2", |project, program| {
            let ServerSource::Installed(command) = locate(project) else { panic!("not found") };
            assert_eq!((command.program.as_str(), command.args.join(" ").as_str()), (program, "--lsp --stdio"));
        });
        with_program("node_modules/.bin/tsc", "echo Version 5.9.3", |project, program| {
            assert!(!matches!(locate(project), ServerSource::Installed(command) if command.program == program));
            let settings = typescript.configuration("typescript", project).unwrap().unwrap();
            assert!(settings.starts_with(r#"{"js/ts":{"#), "{settings}");
        });
    }

    #[cfg(unix)]
    #[test]
    fn python_servers_of_the_project_come_first() {
        let python = bundled().iter().find(|plugin| plugin.name() == "python").unwrap();
        assert_eq!(python.servers().iter().map(|server| server.id.as_str()).collect::<Vec<_>>(), ["ty", "ruff"]);
        with_program(".venv/bin/ruff", "exit 0", |project, program| {
            let ServerSource::Installed(command) = python.locate("ruff", project).unwrap() else { panic!("not found") };
            assert_eq!((command.program.as_str(), &command.args[..]), (program, &["server".to_owned()][..]));
        });
    }

    /// The workspaces that the Rust plugin gives rust-analyzer for a project with these files.
    fn workspaces(files: &[(&str, &str)]) -> Option<String> {
        static LAST: AtomicUsize = AtomicUsize::new(0);
        let name = format!("jolt-plugins-{}-{}", std::process::id(), LAST.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let paths: Vec<_> = files.iter().map(|(path, _)| root.join(path)).collect();
        let find_files = Arc::new(move |name: &str| paths.iter().filter(|path| path.ends_with(name)).cloned().collect());
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let options = rust.initialization_options("rust-analyzer", &Project { root: root.clone(), find_files }).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        options
    }

    #[test]
    fn rust_analyzer_gets_every_workspace() {
        let package = "[package]\nname = \"a\"";
        let search = r#""workspace":{"symbol":{"search":{"excludeImports":true,"limit":1000}}}"#;
        let linked = |projects: &str| Some(format!(r#"{{"linkedProjects":[{projects}],{search}}}"#));
        assert_eq!(workspaces(&[]), Some(format!("{{{search}}}")));
        let nested = workspaces(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"tools\"]"),
            ("crates/a/Cargo.toml", package),
            ("crates/broken/Cargo.toml", "[package"),
            ("plugins/Cargo.toml", "[workspace]\nmembers = [\"*\"]"),
            ("plugins/rust/Cargo.toml", package),
            ("tools/Cargo.toml", package),
            ("tools-more/Cargo.toml", package),
        ]);
        assert_eq!(nested, linked(r#""Cargo.toml","plugins/Cargo.toml","tools/Cargo.toml""#));
        // Windows has no quotes in names.
        let (folder, written) = if cfg!(windows) { ("a 1", "a 1") } else { ("a \"1\"", r#"a \"1\""#) };
        let separate = workspaces(&[("b/c/Cargo.toml", package), (&format!("{folder}/Cargo.toml"), package)]);
        assert_eq!(separate, linked(&format!(r#""{written}/Cargo.toml","b/c/Cargo.toml""#)));
    }

    #[test]
    fn unknown_servers_are_unavailable() {
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let project = Project { root: env!("CARGO_MANIFEST_DIR").into(), find_files: Arc::new(|_| Vec::new()) };
        let source = rust.locate("no-such-server", &project).unwrap();
        assert!(matches!(source, ServerSource::Unavailable(_)), "{source:?}");
    }

    #[test]
    fn endless_calls_stop() {
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let result = rust.call(None, |instance, store| {
            store.set_fuel(10)?;
            instance.call_servers(store)
        });
        assert!(result.is_err());
    }
}
