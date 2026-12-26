//! Builds the plugins in `plugins/` and compiles them to machine code for the target.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

include!("src/config.rs");

const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// What the main thread has on macOS and Linux. On Windows it has 1 MB, too little to compile the plugins in a release build.
const STACK: usize = 8 << 20;

fn main() {
    std::thread::Builder::new().stack_size(STACK).spawn(build).unwrap().join().unwrap();
}

fn build() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let plugins_dir = manifest_dir.join("../../plugins").canonicalize().unwrap();
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/config.rs");
    println!("cargo::rerun-if-changed=wit");
    println!("cargo::rerun-if-changed={}", plugins_dir.display());

    let target_dir = out_dir.join("plugins");
    build_plugins(&plugins_dir, &target_dir);

    let mut config = engine_config();
    config.target(&env::var("TARGET").unwrap()).unwrap();
    let engine = wasmtime::Engine::new(&config).unwrap();

    let mut names: Vec<String> = fs::read_dir(&plugins_dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    names.sort();

    let mut bundled = String::from("const BUNDLED: &[(&str, &[u8])] = &[\n");
    for name in names {
        let module = target_dir.join(WASM_TARGET).join("release").join(format!("jolt_plugin_{name}.wasm"));
        let compiled = out_dir.join(format!("{name}.cwasm"));
        fs::write(&compiled, compile(&engine, &module)).unwrap();
        writeln!(bundled, "    ({name:?}, include_bytes!({:?})),", compiled.display().to_string()).unwrap();
    }
    bundled.push_str("];\n");
    fs::write(out_dir.join("bundled.rs"), bundled).unwrap();
}

fn build_plugins(plugins_dir: &Path, target_dir: &Path) {
    let status = Command::new(env::var_os("CARGO").unwrap())
        .current_dir(plugins_dir)
        .args(["build", "--release", "--locked", "--target", WASM_TARGET, "--target-dir"])
        .arg(target_dir)
        // These are for the outer build's target.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        // rust-analyzer builds with a copy of the outer workspace's lock file.
        .env_remove("CARGO_RESOLVER_LOCKFILE_PATH")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .status()
        .unwrap();
    assert!(status.success(), "building the plugins failed; they need `rustup target add {WASM_TARGET}`");
}

fn compile(engine: &wasmtime::Engine, module: &Path) -> Vec<u8> {
    let module = fs::read(module).unwrap_or_else(|error| panic!("{}: {error}", module.display()));
    let component = wit_component::ComponentEncoder::default().validate(true).module(&module).unwrap().encode().unwrap();
    engine.precompile_component(&component).unwrap()
}
