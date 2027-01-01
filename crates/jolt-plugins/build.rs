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

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    api: String,
    parts: Parts,
    #[serde(default)]
    languages: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    worker: Option<String>,
    ui: Option<String>,
}

fn build() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let plugins_dir = manifest_dir.join("../../plugins").canonicalize().unwrap();
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/config.rs");
    println!("cargo::rerun-if-changed=wit");
    println!("cargo::rerun-if-changed={}", plugins_dir.display());

    println!("cargo::rerun-if-changed=../jolt-markdown");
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

    let mut resolve = wit_parser::Resolve::default();
    let (package, _) = resolve.push_dir("wit").unwrap();
    let world = |name| resolve.select_world(&[package], Some(name)).unwrap();
    let worker = world("language-plugin");
    let client = world("client-plugin");
    let mut workers = String::from("const BUNDLED: &[(&str, &[u8])] = &[\n");
    let mut clients = String::from("const CLIENTS: &[ClientPart] = &[\n");
    let mut markdown = false;
    for name in names {
        let path = plugins_dir.join(&name).join("plugin.toml");
        let manifest: Manifest = toml::from_str(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(manifest.id, name, "plugin ID must match its directory");
        assert_eq!(manifest.api, "0.1", "unsupported plugin API for {name}");
        assert!(!manifest.name.trim().is_empty(), "{name} needs a display name");
        let parts = manifest.parts;
        assert!(parts.worker.is_some() || parts.ui.is_some(), "{name} has no components");
        if parts.ui.is_some() {
            assert!(!manifest.languages.is_empty(), "{name} must declare which languages activate its UI");
            markdown |= name == "markdown" && manifest.languages.iter().any(|id| id == "markdown");
        }
        for (part, file, world, bundle) in [("worker", parts.worker, worker, &mut workers), ("ui", parts.ui, client, &mut clients)] {
            let Some(file) = file else { continue };
            assert!(file.ends_with(".wasm") && Path::new(&file).file_name() == Some(file.as_ref()), "invalid {part} artifact for {name}");
            let module = target_dir.join(WASM_TARGET).join("release").join(file);
            let compiled = out_dir.join(format!("{name}-{part}.cwasm"));
            fs::write(&compiled, compile(&engine, &module, &resolve, world)).unwrap();
            let file = compiled.display().to_string();
            if part == "ui" {
                writeln!(
                    bundle,
                    "    ClientPart {{ id: {name:?}, languages: &{:?}, code: include_bytes!({file:?}) }},",
                    manifest.languages
                )
                .unwrap();
            } else {
                writeln!(bundle, "    ({name:?}, include_bytes!({file:?})),").unwrap();
            }
        }
    }
    assert!(markdown, "Jolt requires the Markdown UI component");
    for (file, mut bundle) in [("bundled.rs", workers), ("clients.rs", clients)] {
        bundle.push_str("];\n");
        fs::write(out_dir.join(file), bundle).unwrap();
    }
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

fn compile(engine: &wasmtime::Engine, module: &Path, resolve: &wit_parser::Resolve, world: wit_parser::WorldId) -> Vec<u8> {
    let bytes = fs::read(module).unwrap_or_else(|error| panic!("{}: {error}", module.display()));
    let component = wit_component::ComponentEncoder::default().validate(true).module(&bytes).unwrap().encode().unwrap();
    wit_component::targets(resolve, world, &component, false)
        .unwrap_or_else(|e| panic!("{} does not match its WIT world: {e:#}", module.display()));
    engine.precompile_component(&component).unwrap()
}
