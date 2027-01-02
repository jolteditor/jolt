# Markdown grammar build experiment

Run `./test.sh` on macOS with Rust's wasm32-unknown-unknown target, Python 3,
curl, shasum, tar and Homebrew LLVM (or set CLANG). The empty guest crate runs
build.rs for the WASM target so tree-sitter-language supplies its C headers.
The two grammar modules stay in Cargo's OUT_DIR. The native driver loads them
in Tree-sitter and compares them with the matching native crate.

The first build downloads a pinned GitHub release and checks its SHA-256 before
extraction. Set GRAMMAR_OFFLINE=1 to require a cached archive in OUT_DIR.
Cargo offline mode alone still allows curl. Use only with trusted releases.
This standalone workspace has no effect on Jolt's build or plugin format.
