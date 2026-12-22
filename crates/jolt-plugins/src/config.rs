// Shared with `build.rs`: machine code loads only into an engine with the settings it was compiled for.

fn engine_config() -> wasmtime::Config {
    let mut config = wasmtime::Config::new();
    // Stops a plugin that never returns, without counting the time spent in the host.
    config.consume_fuel(true);
    config
}
