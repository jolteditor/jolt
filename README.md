<p align="center"><img src="logo/banner.svg" alt="Jolt" width="640"></p>

# A familiar editor. Rebuilt in Rust.

Jolt is a free, open-source code editor for macOS, Windows and Linux. It ports the layout,
shortcuts and editing workflow of the [IntelliJ Platform](https://github.com/JetBrains/intellij-community) to Rust.
The editor runs natively on your computer, even when you’re working on a Linux server over SSH.

[Download Jolt](https://jolteditor.com/download) · [Canary builds](https://jolteditor.com/download/canary) · [Feature tour](https://jolteditor.com/#features)

[![Jolt in dark mode with its own Rust source open, Git changes in the gutter and passing tests in the terminal](docs/jolt.png)](docs/jolt.png)

> Jolt is in early development. Expect missing features and breaking changes.

## Features

- **Editor**

  Open files side by side, edit several lines at once and use live templates for
  code you write often. You can change the keymap, theme and editor colors.

- **Search**

  Press Shift twice to find a file, a symbol, an action or a bit of text.
  Preview a match and press Shift+Enter to open it in a split.

- **Languages**

  Tree-sitter handles syntax highlighting. Completion, diagnostics, navigation
  and quick fixes depend on the language server you use.

- **Git**

  Compare files side by side and edit them in the diff. Commit individual changes,
  browse the history of a file and switch between branches or worktrees.

- **Terminal**

  Run tests in one tab and a coding agent in another. Changes show up in the editor
  as the agent makes them.

- **Remote projects**

  The window runs on your computer. Files, Git, search, language servers
  and terminals stay on the server. If you lose the connection, your terminals keep running.

## Installation

The [download page](https://jolteditor.com/download) has installers and instructions for Homebrew,
apt, dnf and the shell and PowerShell scripts.

To try changes before the next release, install [Jolt Canary](https://jolteditor.com/download/canary).
You can keep both versions installed.

## Building and running

Jolt needs a recent stable Rust toolchain (edition 2024), `git` on the `PATH`, and [Zig](https://ziglang.org/download) in the version
that `packaging/zig-version` names.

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
