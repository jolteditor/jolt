"""Build against an isolated Tree-sitter copy. Never patch the Cargo registry."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

packages = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version=1"]))["packages"]
source = next(Path(p["manifest_path"]).parent for p in packages if p["name"] == "tree-sitter")
expected = "dff9e3da999fce5645691d9d4f2533b930eb7f030aa2d8ca894e43bf7c561d81"
if hashlib.sha256((source / "src/wasm_store.c").read_bytes()).hexdigest() != expected:
    raise RuntimeError("host.patch requires the original tree-sitter 0.27.3 source")

host = Path("target/experiment")
host.mkdir(parents=True, exist_ok=True)
tree = host / "tree-sitter"
if tree.exists():
    shutil.rmtree(tree)
shutil.copytree(source, tree)
subprocess.run(["patch", "-s", str(tree / "src/wasm_store.c"), "buffer/host.patch"], check=True)
shutil.copy("Cargo.lock", host)
(host / "Cargo.toml").write_text(Path("Cargo.toml").read_text() + """
[[bin]]
name = "buffer-test"
path = "../../buffer/main.rs"

[patch.crates-io]
tree-sitter = { path = "tree-sitter" }
""")
