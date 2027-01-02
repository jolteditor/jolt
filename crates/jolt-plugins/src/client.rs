//! Persistent client components. Only the compiled code and the memory budget
//! are shared between projects. The linker has no WASI or worker functions.

mod formatting;
mod memory;
pub use formatting::Changes;

pub type SharedSession = std::rc::Rc<std::cell::RefCell<Session>>;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result, ensure};
use memory::{Memory, Usage};
use wasmtime::{
    Engine, Store,
    component::{Component, Linker},
};

wasmtime::component::bindgen!({ world: "client-plugin", path: "wit" });

struct ClientPart {
    id: &'static str,
    languages: &'static [&'static str],
    code: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/clients.rs"));

/// Read the manifest without loading any executable code.
pub fn handles_language(language: &str) -> bool {
    CLIENTS.iter().any(|part| part.languages.contains(&language))
}

/// Initial safeguards for the bundled component. Tune against real editing
/// workloads as the editor hooks migrate. Memory ceilings are in bytes.
#[derive(Clone, Copy)]
pub struct Limits {
    pub per_instance: usize,
    pub total: usize,
    pub fuel_per_call: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { per_instance: 64 << 20, total: 512 << 20, fuel_per_call: 500_000_000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statistics {
    pub bytes: usize,
    pub peak: usize,
    pub denials: usize,
}

/// One per client. Creating a project does not initialize Wasmtime.
#[derive(Clone)]
pub struct Runtime {
    limits: Limits,
    usage: Arc<Usage>,
    components: Arc<OnceLock<Result<BTreeMap<&'static str, Component>>>>,
}

impl Runtime {
    pub fn new(limits: Limits) -> Self {
        Self { limits, usage: Default::default(), components: Default::default() }
    }

    pub fn session(&self) -> Session {
        Session { runtime: self.clone(), plugins: Default::default() }
    }

    pub fn statistics(&self) -> Statistics {
        self.usage.statistics()
    }

    fn component(&self, id: &str) -> Result<&Component> {
        let components = self
            .components
            .get_or_init(|| {
                let engine = Engine::new(&super::engine_config())?;
                CLIENTS
                    .iter()
                    .map(|part| {
                        // SAFETY: only the local build script's precompiled components
                        // are embedded here. Remote projects cannot supply code.
                        let component = unsafe { Component::deserialize(&engine, part.code) }?;
                        Ok((part.id, component))
                    })
                    .collect()
            })
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        components.get(id).with_context(|| format!("missing client component {id}"))
    }
}

/// Source payload transferred to the current instance, excluding WIT metadata.
#[derive(Clone, Copy, Debug, Default)]
pub struct Transfers {
    pub snapshots: usize,
    pub updates: usize,
    pub bytes: u64,
}

struct Instance {
    transfers: Transfers,
    revision: u64,
    snapshot: Option<ropey::Rope>,
    bindings: ClientPlugin,
    store: Store<Memory>,
}

impl Instance {
    fn new(runtime: &Runtime, id: &str, usage: Arc<Usage>) -> Result<Self> {
        let component = runtime.component(id)?;
        let engine = component.engine();
        let mut store = Store::new(engine, Memory::new(runtime.usage.clone(), usage, runtime.limits));
        store.limiter(|memory| memory);
        store.set_fuel(runtime.limits.fuel_per_call)?;
        let bindings = ClientPlugin::instantiate(&mut store, component, &Linker::new(engine))?;
        let mut instance = Self { bindings, store, snapshot: None, revision: 0, transfers: Transfers::default() };
        let actual = instance.invoke(runtime.limits.fuel_per_call, |bindings, store| bindings.call_initialize(store))?;
        ensure!(actual == id, "expected {id}, component returned {actual:?}");
        Ok(instance)
    }

    fn invoke<T>(&mut self, fuel: u64, f: impl FnOnce(&ClientPlugin, &mut Store<Memory>) -> wasmtime::Result<T>) -> Result<T> {
        self.store.set_fuel(fuel)?;
        Ok(f(&self.bindings, &mut self.store)?)
    }
}

#[derive(Default)]
struct Slot {
    instance: Option<Instance>,
    starts: usize,
    failures: usize,
    usage: Arc<Usage>,
}

impl Slot {
    // A failed call may have left arbitrary guest state behind, including
    // partially lifted results. Only a later request may start a fresh store.
    fn call<T>(&mut self, runtime: &Runtime, id: &str, f: impl FnOnce(&mut Instance) -> Result<T>) -> Result<T> {
        const MAX_FAILURES: usize = 3;
        ensure!(self.failures < MAX_FAILURES, "client plugin {id} suspended for this session");
        let result = (|| {
            if self.instance.is_none() {
                self.instance = Some(Instance::new(runtime, id, self.usage.clone())?);
                self.starts += 1;
            }
            f(self.instance.as_mut().unwrap())
        })();
        if result.is_err() {
            self.instance = None;
            self.failures += 1;
        }
        result.with_context(|| format!("client plugin {id}"))
    }
}

/// Owned by the project, independently of the worker connection. Mutable
/// access serializes guest calls. No locking or GPUI references enter Wasm.
pub struct Session {
    runtime: Runtime,
    plugins: BTreeMap<&'static str, Slot>,
}

impl Session {
    pub fn activate_language(&mut self, language: &str) -> Result<()> {
        for part in CLIENTS.iter().filter(|part| part.languages.contains(&language)) {
            self.plugins.entry(part.id).or_default().call(&self.runtime, part.id, |_| Ok(()))?;
        }
        Ok(())
    }

    pub fn statistics(&self) -> impl Iterator<Item = PluginStatus> + '_ {
        self.plugins.iter().map(|(&id, slot)| PluginStatus {
            id,
            transfers: slot.instance.as_ref().map(|i| i.transfers).unwrap_or_default(),
            starts: slot.starts,
            failures: slot.failures,
            memory: slot.usage.statistics(),
        })
    }
}

#[derive(Debug)]
pub struct PluginStatus {
    pub transfers: Transfers,
    pub id: &'static str,
    pub starts: usize,
    pub failures: usize,
    pub memory: Statistics,
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::{Memory as LinearMemory, MemoryType};

    const PAGE: usize = 65536;

    #[test]
    fn required_markdown_has_no_imports_and_is_lazy_per_project() {
        let runtime = Runtime::new(Limits::default());
        let mut first = runtime.session();
        let mut second = runtime.session();
        first.activate_language("rust").unwrap();
        assert!(runtime.components.get().is_none());
        first.activate_language("markdown").unwrap();
        let component = runtime.component("markdown").unwrap();
        assert_eq!(component.component_type().imports(component.engine()).count(), 0);
        let initial = runtime.statistics().bytes;
        assert!(initial > 0);
        first.activate_language("markdown").unwrap();
        assert_eq!(first.statistics().next().unwrap().starts, 1);
        assert_eq!(runtime.statistics().bytes, initial);
        assert_eq!(second.statistics().count(), 0);
        second.activate_language("markdown").unwrap();
        assert_eq!(runtime.statistics().bytes, 2 * initial);
        drop(first);
        assert_eq!(runtime.statistics().bytes, initial);
        drop(second);
        assert_eq!(runtime.statistics().bytes, 0);
    }

    #[test]
    fn returned_strings_and_fuel_do_not_accumulate_between_calls() {
        let runtime = Runtime::new(Limits::default());
        let mut instance = Instance::new(&runtime, "markdown", Default::default()).unwrap();
        let initial = runtime.statistics().bytes;
        // Exercise the generated lowering, lifting and post-return on the
        // same guest heap. Only the test calls initialize more than once.
        for _ in 0..10000 {
            let id = instance.invoke(100_000, |bindings, store| bindings.call_initialize(store)).unwrap();
            assert_eq!(id, "markdown");
        }
        assert_eq!(runtime.statistics().bytes, initial);
    }

    #[test]
    fn trap_discards_only_the_failed_store_and_never_replays_the_call() {
        let runtime = Runtime::new(Limits::default());
        let mut session = runtime.session();
        session.activate_language("markdown").unwrap();
        let mut other = runtime.session();
        other.activate_language("markdown").unwrap();
        let other_bytes = other.statistics().next().unwrap().memory.bytes;
        let mut calls = 0;
        let result = session.plugins.get_mut("markdown").unwrap().call(&runtime, "markdown", |instance| {
            calls += 1;
            instance.invoke(0, |bindings, store| bindings.call_initialize(store))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
        assert_eq!(runtime.statistics().bytes, other_bytes);
        session.activate_language("markdown").unwrap();
        let status = session.statistics().next().unwrap();
        assert_eq!((status.starts, status.failures), (2, 1));
        assert_eq!(other.statistics().next().unwrap().starts, 1);
    }

    #[test]
    fn failed_initial_allocation_leaves_no_charge_and_recurring_faults_stop() {
        let runtime = Runtime::new(Limits { per_instance: PAGE, ..Limits::default() });
        let mut session = runtime.session();
        for _ in 0..3 {
            assert!(session.activate_language("markdown").is_err());
            assert_eq!(runtime.statistics().bytes, 0);
        }
        assert_eq!(runtime.statistics().denials, 3);
        assert_eq!(session.statistics().next().unwrap().memory.denials, 3);
        let error = session.activate_language("markdown").unwrap_err();
        assert!(error.to_string().contains("suspended"));
        assert_eq!(runtime.statistics().denials, 3);
    }

    #[test]
    fn multiple_memories_share_the_instance_ceiling_and_projects_share_the_client_ceiling() {
        let runtime = Runtime::new(Limits { per_instance: 3 * PAGE, total: 4 * PAGE, ..Limits::default() });
        let engine = Engine::new(&super::super::engine_config()).unwrap();
        let store = || {
            let mut store = Store::new(&engine, Memory::new(runtime.usage.clone(), Default::default(), runtime.limits));
            store.limiter(|m| m);
            store
        };
        let mut first = store();
        let mut second = store();
        let ty = || MemoryType::new(1, None).unwrap();
        let memory = LinearMemory::new(&mut first, ty()).unwrap();
        let extra = LinearMemory::new(&mut first, ty()).unwrap();
        memory.grow(&mut first, 1).unwrap();
        assert!(extra.grow(&mut first, 1).is_err());
        assert_eq!(runtime.statistics().bytes, 3 * PAGE);
        let other = LinearMemory::new(&mut second, ty()).unwrap();
        assert!(other.grow(&mut second, 1).is_err());
        assert_eq!(runtime.statistics(), Statistics { bytes: 4 * PAGE, peak: 4 * PAGE, denials: 2 });
        drop(first);
        other.grow(&mut second, 2).unwrap();
        assert_eq!(runtime.statistics().bytes, 3 * PAGE);
        drop(second);
        assert_eq!(runtime.statistics().bytes, 0);
    }
}
