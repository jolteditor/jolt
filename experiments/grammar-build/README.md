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

The stock driver compares four sets of modules using Clang -O3 and the same release.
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

## Shared buffered lexer experiment

Run `./test.sh --buffer` with the same prerequisites and the system `patch`
tool. It copies the pinned Tree-sitter 0.27.3 crate to target/experiment,
checks the original wasm_store.c hash and patches that copy. The normal
`./test.sh` driver continues to use stock Tree-sitter. Both drivers use the
same release and measurements. The build produces six sets of grammars in
total. Each driver loads its own subset.

The two new variants compile the original scanner and include the original
parser from guest/adapter.h. A compiler definition renames the original
language entry point. The adapter exports its original name and wraps the
parser and scanner callbacks. The same header works for both Markdown
grammars without rewriting any of their source. The old EOF comparator
still uses its earlier source rewrite.

- `buffer` asks for up to 64 bytes after a host advance, bounded by the
  current UTF-8 chunk and included range. The adapter consumes nonzero
  ASCII locally and handles EOF checks. Skips and other characters go back
  to the host. Token marks still call the host.
- `local` also records the latest token end as an offset. The host applies
  it before the next callback or on return. It checks the original bytes
  and updates the byte position and column together for simple ASCII runs.
  Newlines, intermediate marks and logging use ordinary lexer advances.

The buffer extends the WASM lexer layout. Only use these modules with this
matching experimental host and trusted fixtures. There is no ABI negotiation
or validation for arbitrary plugins. The adapter assumes one active lexer
per instance and the pinned TSLexer layout. Other languages, keyword lexers,
traps and cancellation are untested. The patch depends on private Tree-sitter
fields. Its fast path follows src/lexer.c in Tree-sitter (see buffer/LICENSE.tree-sitter).

Both drivers check chunk sizes of 1, 3, 17, 64 and 65 bytes, disjoint included
ranges, embedded NUL, CRLF and Unicode around 64- and 128-byte boundaries.
Each driver checks both the block and inline grammars.

### Buffered results on Apple M3 Pro

Values in microseconds. Stock columns show a separate stock host run.
Remaining columns show the median of three run medians with the patched
host, including native as a reference. The patch adds work to host callbacks,
so comparing only against the patched base exaggerates the gain.

| Case | Stock base | Stock EOF | Native | Patched base | Patched EOF | Buffer | Local |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| architecture | 3776 | 3656 | 2650 | 4356 | 4054 | 4432 | 4087 |
| long-line | 7561 | 5940 | 2008 | 10919 | 7804 | 9667 | 4333 |
| edit-README | 192 | 187 | 172 | 196 | 189 | 189 | 188 |
| edit-docs/architecture | 1157 | 1130 | 1042 | 1219 | 1147 | 1136 | 1135 |
| edit-docs/features | 5721 | 5618 | 5414 | 5905 | 5678 | 5689 | 5695 |
| edit-docs/plugin-syntax | 183 | 179 | 164 | 189 | 182 | 182 | 179 |
| edit-docs/markdown-plugin | 1424 | 1403 | 1334 | 1466 | 1421 | 1425 | 1410 |
| inline | 9076 | 8574 | 6726 | 9027 | 8655 | 9357 | 8983 |

Local marking and buffering together helped the long ASCII line. The five
incremental cases were close to stock EOF, and the full document and inline
examples were slower. The long-line gain alone does not justify adopting this
host patch for general editing.
