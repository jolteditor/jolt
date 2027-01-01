//! Logical Wasm bytes charged to a project instance and to the whole client.
//! A reservation lives as long as its store, including between calls.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use wasmtime::ResourceLimiter;

#[derive(Default)]
pub(super) struct Usage {
    bytes: AtomicUsize,
    peak: AtomicUsize,
    denials: AtomicUsize,
}

impl Usage {
    pub(super) fn statistics(&self) -> super::Statistics {
        super::Statistics { bytes: self.bytes.load(Relaxed), peak: self.peak.load(Relaxed), denials: self.denials.load(Relaxed) }
    }
}

pub(super) struct Memory {
    usage: Arc<Usage>,
    limits: super::Limits,
    plugin: Arc<Usage>,
    bytes: usize,
}

impl Memory {
    pub(super) fn new(usage: Arc<Usage>, plugin: Arc<Usage>, limits: super::Limits) -> Self {
        Self { usage, plugin, limits, bytes: 0 }
    }
}

impl ResourceLimiter for Memory {
    fn memory_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        // Wasmtime also calls this for initial memory (current == 0). A
        // component can contain several memories. Charge all of their deltas.
        let delta = desired - current;
        if maximum.is_none_or(|max| desired <= max)
            && delta <= self.limits.per_instance.saturating_sub(self.bytes)
            && let Ok(before) =
                self.usage.bytes.try_update(Relaxed, Relaxed, |used| used.checked_add(delta).filter(|total| *total <= self.limits.total))
        {
            self.bytes += delta;
            self.plugin.bytes.store(self.bytes, Relaxed);
            self.plugin.peak.fetch_max(self.bytes, Relaxed);
            self.usage.peak.fetch_max(before + delta, Relaxed);
            return Ok(true);
        }
        self.plugin.denials.fetch_add(1, Relaxed);
        self.usage.denials.fetch_add(1, Relaxed);
        Ok(false)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        // This callback can occur without a matching memory_growing call.
        // Trap and discard the entire store to unwind the exact reservation.
        Err(error)
    }

    fn table_growing(&mut self, _: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired <= 65_536 && maximum.is_none_or(|max| desired <= max))
    }

    fn tables(&self) -> usize {
        16
    }

    fn memories(&self) -> usize {
        16
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.plugin.bytes.store(0, Relaxed);
        self.usage.bytes.fetch_sub(self.bytes, Relaxed);
    }
}
