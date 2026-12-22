//! Runs Jolt's plugins: WebAssembly components that add the language support that LSP doesn't cover,
//! such as finding a language server. The interface is `wit/plugin.wit`, the plugins are in `plugins/`.
//!
//! A plugin reaches only what the `host` interface gives it. It keeps no state: each call gets a
//! fresh instance.

mod host;

use std::path::Path;
use std::sync::OnceLock;

use anyhow::Result;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::error::Context as _;
use wasmtime::{Engine, Store};

pub use bindings::jolt::plugin::types::{Command, Download};
pub use bindings::{Server, ServerSource};
use host::Host;

mod bindings {
    wasmtime::component::bindgen!({ world: "language-plugin", path: "wit" });
}

include!("config.rs");
include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

/// Far more than a call needs: it only has to stop endless loops.
const FUEL: u64 = 1_000_000_000;
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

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
    /// them, so call it in the background, and only for a project the user trusts.
    pub fn locate(&self, server: &str, root: &Path) -> Result<ServerSource> {
        self.call(Some(root), |instance, store| instance.call_locate(store, server))
    }

    /// The JSON for LSP's `initializationOptions`.
    pub fn initialization_options(&self, server: &str) -> Result<Option<String>> {
        self.call(None, |instance, store| instance.call_initialization_options(store, server))
    }

    /// Without a `root`, the plugin can't run programs.
    fn call<T>(
        &self,
        root: Option<&Path>,
        function: impl FnOnce(&bindings::LanguagePlugin, &mut Store<Host>) -> wasmtime::Result<T>,
    ) -> Result<T> {
        let mut store = Store::new(&self.engine, Host::new(self.name, root, MEMORY_LIMIT));
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL)?;
        let instance = bindings::LanguagePlugin::instantiate(&mut store, &self.component, &self.linker)?;
        Ok(function(&instance, &mut store).with_context(|| format!("plugin {}", self.name))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_plugins_load() {
        assert_eq!(bundled().len(), BUNDLED.len());
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let [server] = rust.servers() else { panic!("{:?}", rust.servers()) };
        assert_eq!(server.id, "rust-analyzer");
        assert_eq!(server.file_patterns, ["*.rs"]);
        assert_eq!(rust.initialization_options("rust-analyzer").unwrap(), None);
    }

    #[test]
    fn unknown_servers_are_unavailable() {
        let rust = bundled().iter().find(|plugin| plugin.name() == "rust").unwrap();
        let source = rust.locate("no-such-server", Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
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
