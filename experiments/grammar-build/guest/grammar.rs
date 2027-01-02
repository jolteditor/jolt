use std::{env, path::PathBuf, process::Command};
fn run(c: &mut Command) {
    assert!(c.status().unwrap_or_else(|e| panic!("{c:?} {e}")).success(), "{c:?}");
}
pub fn release(url: &str, hash: &str, modules: &[(&str, &str)]) {
    for f in ["build.rs", "grammar.rs", "opt.rs", "adapter.h"] {
        println!("cargo:rerun-if-changed={f}");
    }
    for k in ["CLANG", "GRAMMAR_OFFLINE"] {
        println!("cargo:rerun-if-env-changed={k}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    env::set_current_dir(&out).unwrap();
    let archive = format!("{hash}.tar.gz");
    if !std::path::Path::new(&archive).exists() {
        assert!(env::var_os("GRAMMAR_OFFLINE").is_none(), "missing cached release");
        run(Command::new("curl").args(["-fsSL", "--proto", "=https", "--retry", "2", url, "-o", "download.tmp"]));
    }
    let file = if std::path::Path::new(&archive).exists() { archive.as_str() } else { "download.tmp" };
    let sum = Command::new("shasum").args(["-a", "256", file]).output().unwrap();
    assert!(sum.status.success() && sum.stdout.starts_with(format!("{hash} ").as_bytes()), "release checksum mismatch");
    if file != archive {
        std::fs::rename(file, &archive).unwrap();
    }
    let src = out.join("sources");
    if src.exists() {
        std::fs::remove_dir_all(&src).unwrap();
    }
    std::fs::create_dir(&src).unwrap();
    run(Command::new("tar").args(["-xzf", &archive, "-C", "sources"]));
    let sys = Command::new(env::var_os("RUSTC").unwrap()).args(["--print", "sysroot"]).output().unwrap();
    let ld = format!("{}/lib/rustlib/{}/bin/gcc-ld/wasm-ld", String::from_utf8(sys.stdout).unwrap().trim(), env::var("HOST").unwrap());
    let headers = env::var("DEP_TREE_SITTER_LANGUAGE_WASM_HEADERS").unwrap();
    let adapter = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("adapter.h");
    for variant in ["base", "eof", "marks", "both", "buffer", "local"] {
        std::fs::create_dir_all(variant).unwrap();
        for &(name, path) in modules {
            let dir = src.join(path);
            let mut link = Command::new(&ld);
            link.args(["--shared", "--no-entry", "--allow-undefined", "--strip-all"]).arg(format!("--export=tree_sitter_{name}"));
            for f in ["scanner", "parser"] {
                let input = dir.join(format!("{f}.c"));
                if f == "scanner" && !input.exists() {
                    continue;
                }
                let mut cc = Command::new(env::var("CLANG").unwrap_or("clang".into()));
                let generated = if matches!(variant, "buffer" | "local") {
                    if variant == "local" {
                        cc.arg("-DLOCAL_MARK");
                    }
                    if f == "parser" {
                        cc.args(["-x", "c"])
                            .arg(format!("-Dtree_sitter_{name}=raw_language"))
                            .arg(format!("-DEXPORT_NAME=\"tree_sitter_{name}\""));
                        adapter.clone()
                    } else {
                        input
                    }
                } else {
                    let copy = out.join(variant).join(format!("{name}-{f}.c"));
                    let text = std::fs::read_to_string(input).unwrap();
                    std::fs::write(&copy, crate::opt::transform(text, variant, f == "parser")).unwrap();
                    copy
                };
                let obj = format!("{name}-{f}.o");
                run(cc
                    .args(["--target=wasm32-unknown-unknown", "-std=c11", "-fPIC", "-O3", "-DNDEBUG", "-I", &headers, "-I"])
                    .arg(&dir)
                    .arg("-c")
                    .arg(generated)
                    .arg("-o")
                    .arg(&obj));
                link.arg(obj);
            }
            run(link.arg("-o").arg(format!("{variant}/{name}.wasm")));
        }
    }
}
