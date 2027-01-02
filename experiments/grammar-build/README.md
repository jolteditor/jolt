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

## Benchmark

The script builds four sets of modules using Clang -O3 and the same release.
All transforms operate on temporary C files. The extracted archive is untouched.

- `base` compiles the original parser and scanner.
- `eof` calls the host's EOF callback only when lookahead is zero. This retains
  the distinction between an embedded NUL and the end of input.
- `marks` moves token acceptance past conditional jumps when every jump
  immediately accepts another token. This avoids some host mark_end calls.
- `both` combines the two changes.

These are text transformations for the pinned release. The marks pass assumes
the exact layout of generated lexer states. Neither is a general C optimiser.
No Tree-sitter runtime changes or custom imports are required.

The driver uses tree-sitter 0.27.3 with its default Wasmtime 48 engine and
persistent parsers. Each row reports median microseconds after five warmups.
The order rotates each iteration. Checks outside the timer compare node kinds,
ranges, missing flags and field IDs across all five trees.

Full parses use 25 samples each for architecture.md, a 256,000-byte line and
a separate 10,000-byte inline fixture. Edits use 80 independent insertions per
file spread across five documents. Each timing includes copying and editing
the original block tree and reparsing from contiguous UTF-8. This excludes
inline injections, queries, module loading and UI work. These timings are
not directly comparable to the earlier rope-based experiments.

## Local measurements

Apple M3 Pro, median of three run medians in microseconds, rounded.
A Clippy check overlapped part of the first pass. Small differences may
be measurement noise.

| Case | Native | Base | EOF | Marks | Both |
| --- | ---: | ---: | ---: | ---: | ---: |
| architecture | 2808 | 4075 | 3905 | 4094 | 3889 |
| long-line | 1923 | 7621 | 5437 | 7898 | 5582 |
| edit-README | 184 | 203 | 198 | 204 | 199 |
| edit-docs/architecture | 1110 | 1241 | 1199 | 1242 | 1201 |
| edit-docs/features | 5723 | 6065 | 6035 | 6115 | 6033 |
| edit-docs/plugin-syntax | 178 | 197 | 193 | 198 | 194 |
| edit-docs/markdown-plugin | 1446 | 1550 | 1526 | 1550 | 1531 |
| inline | 7109 | 9115 | 8938 | 9037 | 8897 |
