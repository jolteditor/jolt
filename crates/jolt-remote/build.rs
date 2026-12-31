//! Takes in the workers that `packaging/worker.sh` has made in the folder that `JOLT_WORKERS` names. Without that, Jolt has none.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-env-changed=JOLT_WORKERS");
    let folder = env::var_os("JOLT_WORKERS").map(PathBuf::from);
    let mut code = String::from("&[");
    for processor in ["x86_64", "aarch64"] {
        let Some(folder) = &folder else { continue };
        let file = folder.join(format!("linux-{processor}.gz"));
        println!("cargo::rerun-if-changed={}", file.display());
        let copy = Path::new(&env::var_os("OUT_DIR").unwrap()).join(file.file_name().unwrap());
        fs::copy(&file, &copy).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        code += &format!("({processor:?}, include_bytes!({copy:?})),");
    }
    code += "]";
    fs::write(Path::new(&env::var_os("OUT_DIR").unwrap()).join("workers.rs"), code).unwrap();
}
