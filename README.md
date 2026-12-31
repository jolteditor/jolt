<p align="center"><img src="logo/banner.svg" alt="Jolt" width="640"></p>

# Jolt

Jolt is an editor for working alongside coding agents, on your machine or a remote one.

TODO: Image here

> **Status:** early and under active development. Expect missing features and breaking changes.

## Features

- **A proven workflow:** tool windows, actions and shortcuts, editor, diff, navigation and Git
  integration, ported from the open-source [IntelliJ Platform](https://github.com/JetBrains/intellij-community).
- **Native and fast:** written in Rust and rendered on the GPU, with no JVM.
- **Any language:** highlighting, completion, navigation and refactorings from language servers
  through LSP. *(todo)*
- **Agents built in:** an editor designed around working with coding agents. *(todo)*
- **Remote development:** work on a project on another machine as if it were local. *(todo)*
- **Cross-platform:** macOS, Linux and Windows.

See [`docs/features.md`](docs/features.md) for the full list of features and their status.

## Installation

TODO

## Building and running

Jolt needs a recent stable Rust toolchain (edition 2024), `git` on the `PATH`, and [Zig](https://ziglang.org/download) in the version
that `packaging/zig-version` names, which builds the emulator of the terminal.

```sh
rustup target add wasm32-unknown-unknown  # once: the plugins are built for WebAssembly
cargo run -p jolt                         # opens the current directory as a project
cargo run -p jolt -- path/to/project      # opens another project
cargo run -p jolt -- path/to/project a.rs # opens files in it
cargo run -p jolt -- --line 12 a.rs       # opens a file at a line
cargo test                                # runs the tests
```

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for the development setup, the codebase layout and the rules
for porting code from `intellij-community`.

## License

Jolt is licensed under the [Apache License 2.0](LICENSE). It includes code ported from and files
copied from `intellij-community`, which is also Apache 2.0, and bundles the JetBrains Mono and Inter
fonts under the SIL Open Font License 1.1. See [`NOTICE`](NOTICE) for details.

Jolt is an independent project and is not affiliated with or endorsed by JetBrains.
