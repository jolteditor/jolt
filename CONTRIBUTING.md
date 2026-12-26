# Contributing to Jolt

Jolt starts as a close port of the IntelliJ Platform, quirks included, and will diverge from it
later. This guide covers building and testing Jolt, the codebase layout and the rules for porting
code from `intellij-community`.

## Building and testing

You need a recent stable Rust toolchain (edition 2024) and `git` on the `PATH`. Jolt is developed
on macOS and targets Linux and Windows too, so port the non-macOS branches of IntelliJ's code as
well.

```sh
rustup target add wasm32-unknown-unknown  # once: the plugins are built for WebAssembly
cargo run -p jolt                         # opens the current directory as a project
cargo run -p jolt -- path/to/project      # opens another project
cargo run -p jolt -- path/to/project a.rs # opens files in it
cargo run -p jolt-gallery                 # shows the UI components (see below)
cargo test                                # runs the tests
cargo fmt                                 # formats the code; run before every commit
```

Environment variables:

| Variable | Effect |
|---|---|
| `JOLT_THEME` | Overrides the saved theme, for example `"Islands Light"`, `"Islands Dark"` or `"Darcula"`. |
| `JOLT_SCROLLBAR_STYLE` | `legacy` or `overlay` fixes the scrollbar style, which otherwise follows the system's. |
| `JOLT_DEBUG_SOCKET` | With the `debug-port` feature, the path of the control socket (see below). |
| `JOLT_BACKGROUND` | With the `debug-port` feature, and in the gallery, `1` shows the first window without taking focus. |
| `RUST_LOG` | Log level (`info` by default). |

Settings are stored in `~/Library/Application Support/Jolt` on macOS, `$XDG_CONFIG_HOME/jolt` (or
`~/.config/jolt`) on Linux and `%APPDATA%\Jolt` on Windows.

### Component gallery

`jolt-gallery` shows the components of `jolt-ui`, each in its variants, with what its module's documentation says and the
functions it has. Its window has the themes and compact mode, and everything in it works, so it is the place to look for a
component before writing one, and to see what a change to a theme or a component does.

```sh
cargo run -p jolt-gallery                 # opens it
cargo run -p jolt-gallery -- buttons      # opens a page
cargo run -p jolt-gallery -- --list       # lists the pages, and the modules on each
cargo run -p jolt-gallery -- --capture /tmp/gallery buttons menus --theme all
```

`--capture` saves a picture of each component as it is, hovered, focused and pressed, or of the popup it opens, and an
`index.html` with them all. It takes all pages when none is named, and the Islands themes when no `--theme` is. It works
in the background, so two runs, before and after a change, can be compared.

A new component goes on a page in `crates/jolt-gallery/src/pages`. A test fails while a module of `jolt-ui` is neither on
a page nor in the list of those with nothing to show.

### Debug port

The `debug-port` feature adds a control socket for scripted input and offscreen frame captures:

```sh
JOLT_DEBUG_SOCKET=/tmp/jolt.sock cargo run -p jolt --features debug-port
```

The port takes one command per line, such as `move`, `click`, `key`, `scroll` and `capture PATH`.
The full list is in `crates/jolt/src/debug_port.rs`. It feeds input straight to the window and
renders frames offscreen, so it works while the screen is locked. Use a separate instance and
socket for scripted tests, so they don't disturb the instance you are using.

### Visual parity

Every UI change is checked against IntelliJ built from source, pixel by pixel and in every state:
focused and not, hovered, selected, with files open and not, and while resizing. The scripts in
`scripts/parity` capture Jolt and the reference build side by side and compare them. See
[`docs/visual-parity.md`](docs/visual-parity.md) for how to run them, and
[`docs/architecture.md`](docs/architecture.md#testing-the-ui) for the debug port commands used to
inspect menus and popups.

## Repository layout

| Crate | Purpose |
|---|---|
| `jolt-theme` | Theme JSON files and editor color schemes, with their inheritance and named colors |
| `jolt-icons` | Embedded SVG icons with dark variants and theme color patching |
| `jolt-actions` | The action system, read from IntelliJ's action descriptors, bundles and keymaps |
| `jolt-ui` | Shared gpui components in IntelliJ's design language: trees, lists, popups, toolbars, fields |
| `jolt-platform` | gpui's platform with IntelliJ's text metrics, the zoomed UI's windows and the window buttons' places |
| `jolt-gallery` | A program for development that shows the components of `jolt-ui` |
| `jolt-editor` | The text editor: documents, metrics, gutter, search and painting |
| `jolt-git` | Repository discovery and state, running the `git` executable as git4idea does |
| `jolt-settings` | The Settings dialog, its pages and saved options |
| `jolt-workbench` | The IDE frame: toolbar, tool windows, editor area, project view, Git views |
| `jolt` | The application: startup, main menu and windows |

Dependencies only point down the table. `jolt-theme` and `jolt-icons` don't depend on gpui, so they
stay fast to build and test.

More documentation:

- [`docs/architecture.md`](docs/architecture.md): where each part is ported from, milestones and UI
  testing.
- [`docs/features.md`](docs/features.md): IntelliJ and plugin features, and what Jolt does about
  each.
- [`docs/deferred.md`](docs/deferred.md): features deliberately left out for now, and when to
  revisit them.
- [`docs/fork-candidates.md`](docs/fork-candidates.md): IntelliJ quirks Jolt reproduces for now and
  could improve on later.
- [`docs/distribution.md`](docs/distribution.md): the plan for packages, updates and package managers.

## The upstream reference

Jolt is ported from the open-source `intellij-community` code. The reference checkout lives in
`upstream/intellij-community` and is not committed. To create it:

```sh
git clone --depth 1 --filter=blob:none --sparse \
  https://github.com/JetBrains/intellij-community.git upstream/intellij-community
git -C upstream/intellij-community sparse-checkout set platform license
# Check out more when needed, for example:
git -C upstream/intellij-community sparse-checkout add plugins/terminal
```

`scripts/sync-upstream.sh` copies the bundled themes, icons, action descriptors, message bundles and
keymaps from it and records the upstream commit in `upstream.lock`.

To compare Jolt with the real thing, build and run IntelliJ from the `intellij-community` source.

## Porting guidelines

### Port values, don't measure them

Every size, offset, gap and color must come from IntelliJ's code: the component or UI delegate, its
layout manager, theme keys, insets, icon sizes and font metrics. Don't take a value off a screenshot
and hard-code it, even when it matches. Measuring is for verification only.

When Jolt is off by some pixels, find how IntelliJ arrived at its value, port that rule, and cite
the source in a comment. Name constants after what they are in IntelliJ: the arrow icon's height,
not `16`. A value that depends on the font, a sibling's size or the theme in IntelliJ must depend on
the same thing in Jolt, so that it stays right as those change.

### Build from shared components

Build UI out of shared components, not per-view code. When something you are writing is generic (a
tree, a list, colored text, a toolbar, a popup, a form row), make it a reusable component in
`jolt-ui` or the crate it belongs to, porting the Swing component or UI delegate it comes from.
Before writing a view, look in the [gallery](#component-gallery) for a component that already does
the job, and extend it rather than copying it.

### Mark what doesn't work yet

A control that shows as IntelliJ has it but does nothing yet (a button without an action, an
option that is saved but not applied) gets the unported mark: a dashed purple outline painted over
it, outside the layout (`jolt_ui::unported`). Call `.unported()` on a `Button`, `CheckBox` or
`ActionButton`, `unported_when(...)` on a `CheckBox`, `jolt_ui::unported::wrap` around any other
element, or the `Unported` trait on a positioned `div`. Remove the mark in the change that makes
the control work, and log the gap in `docs/features.md`. `JOLT_UNPORTED_MARKS=0` hides the marks.

Mark a control that is disabled because Jolt lacks what it does too, so that it reads apart from
one IntelliJ disables for the state (no selection, no remote). Menu items from the action groups
start unported: a presenter that decides an item's state calls `set_enabled`, which clears the
mark, and one that only shows an item disabled leaves it. The native menu bar can't draw over its
items, so an unported one ends with "(unported)".

Don't leave out what IntelliJ shows. A menu, toolbar or dialog lists every entry IntelliJ's has, in
its order, with the ones Jolt lacks marked, so that nothing missing goes unnoticed. Build menus from
IntelliJ's action groups where they exist rather than by hand.

### Record fork candidates

When a port reproduces something only for compatibility, add it to
[`docs/fork-candidates.md`](docs/fork-candidates.md): an IntelliJ bug, a workaround, an
inconsistency or a weaker design. Say what IntelliJ does, its source, where Jolt reproduces it and
what a fork could do instead.

### Keep IntelliJ's names

Use Rust naming throughout, but keep IntelliJ's concepts and names where they help map code back to
the original (`UiDefaults`, `ToolWindow`, `ActionButton`). Where the port deliberately behaves
differently, say so in a comment.

## Licensing

Jolt is licensed under Apache 2.0. These rules keep it that way.

- **Ported code is a derivative work.** Start every ported file with the original file's copyright
  line, copied as is, and a line naming the source file in `intellij-community`:

  ```rust
  // Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
  // Modified by the Jolt authors: ported to Rust from platform/util/src/com/intellij/openapi/util/TextRange.java.
  ```

  If several source files are merged into one Rust file, keep a single copyright line with the
  widest year range among them and list the sources:

  ```rust
  // Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
  // Modified by the Jolt authors: ported to Rust from these files in intellij-community:
  // - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt
  // - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorEmptyTextPainter.java
  ```

- **Keep the `NOTICE` file up to date.** It carries over IntelliJ's notice and lists the upstream
  files Jolt bundles.
- **Port only from `intellij-community`.** Features of the paid editions are proprietary and must
  not be reimplemented from their code.
- **Don't use paid JetBrains products as a reference.** Don't study IntelliJ IDEA Ultimate,
  RustRover or other paid products, or their trials, to design Jolt's features or UI. Build only
  from the open-source code.
- **Check third-party code.** `intellij-community` bundles third-party libraries under their own
  licenses (its `license/` folder lists some). Check the license before porting anything that
  depends on them.
- **Use only gpui from Zed.** The `gpui` crate is Apache 2.0, but Zed's other crates (`editor`,
  `language`, `project` and others) are GPL. Don't depend on them or copy code from them.
- **No JetBrains branding.** Don't use "IntelliJ", "JetBrains" or their logos in product names, UI
  or crate names. Describing Jolt as a Rust port of IntelliJ Platform code is fine.
