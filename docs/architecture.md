# Architecture

Jolt ports the IntelliJ Platform from `intellij-community` to Rust, with [gpui](https://github.com/zed-industries/gpui)
for the UI, at a commit of its `master`, which is far ahead of the releases on crates.io (`Cargo.toml` names it). The first goal is the look and feel: the New UI with the Islands theme (IntelliJ's
default since 2025.3), its frame layout, menus, tabs and tool windows. IDE functionality comes later.

## Upstream checkout

`upstream/intellij-community` holds a shallow, sparse clone used as the porting reference. It is not
committed (see `.gitignore`). To recreate it:

```sh
git clone --depth 1 --filter=blob:none --sparse \
  https://github.com/JetBrains/intellij-community.git upstream/intellij-community
git -C upstream/intellij-community sparse-checkout set platform license
# Check out more when needed, for example: git -C upstream/intellij-community sparse-checkout add plugins/terminal
```

Files Jolt bundles unmodified (theme JSON, SVG icons, action descriptors, message bundles, keymaps, the JetBrains Mono font) are copied by `scripts/sync-upstream.sh`, which
reads them with `git show` and records the upstream commit in `upstream.lock`.

## What to port from where

- **Behavior, layout and sizes** come from the Swing implementation: `platform/util/ui` (`JBUI.CurrentTheme`
  holds most metrics and theme keys), `platform/platform-api` (component APIs) and `platform/platform-impl`
  (the frame, tool windows, editor tabs, status bar, and `openapi/application/impl/islands` for the
  Islands look).
- **Component styling** comes from Jewel (`platform/jewel`), JetBrains' implementation of the same design
  system in Compose. It is declarative like gpui, and `int-ui/int-ui-standalone/.../styling` lists the
  colors, sizes and states of each component in one place.
- **Data** (themes, icons, later keymaps, action definitions and editor color schemes) is copied as is
  and read at runtime, the way IntelliJ reads it.

Only the open-source code is a reference. Paid JetBrains products (IntelliJ IDEA Ultimate,
RustRover and the others, trials included) are not studied for Jolt's features or UI. To compare
Jolt with the real thing, run IntelliJ built from the `intellij-community` source.

Check every change against IntelliJ built from source as it is made, both its look (compare
screenshots pixel by pixel, all states: focused and not, files open and not) and its behavior.

Theme keys such as `MainToolbar.background` are looked up verbatim, so the theme files work unchanged.
IntelliJ's unscaled pixels map one to one to gpui's logical pixels: gpui applies the display scale.

## Crates

| Crate | Purpose | Ported from |
|---|---|---|
| `jolt-theme` | Reads `*.theme.json`, merges the parent chain, resolves named colors and `*` rules into `UiDefaults`; reads editor color schemes (`*.xml`) with their parent schemes | `ide/ui/UITheme.kt`, `UIThemeBean.kt`, `ColorMap.kt`, `uiThemeParser.kt`; `JBColor`; `ColorsSchemeSerDe.java`, `TextAttributesReader.java` |
| `jolt-icons` | Embedded SVG icons with `_dark` variants and theme color patching | `platform/icons`, the icon `ColorPalette` patcher |
| `jolt-actions` | Actions and groups read from IntelliJ's bundled action descriptors and Jolt's own (`jolt_actions.xml`), their texts from its message bundles and shortcuts from its keymaps; menus built from groups | `ActionPluginRegistrar.kt`, `DefaultActionGroup.java`, `MacOSDefaultKeymap.kt` |
| `jolt-ui` | gpui building blocks: the active theme, `JBUI.CurrentTheme` metrics, icons, action buttons, separators; later popups, lists, trees, scrollbars, text fields | `platform/util/ui`, `platform/platform-api` UI components, Jewel |
| `jolt-platform` | What gpui runs on: its own platform, with Swing's integer text metrics, windows that report a larger screen scale for the zoomed UI, windows' shadows on Wayland, and the places of macOS's window buttons | None |
| `jolt-gallery` | A program for development, not released: the components of `jolt-ui` in their variants and in any theme, and captures of them in every state | None |
| `jolt-editor` | The text editor: rope-backed documents with IntelliJ's file size limits, line metrics, the New UI gutter, and painting of only the visible lines (text, line numbers, caret row, right margin, caret) | `editor/impl/view/EditorView.java`, `EditorPainter.java`, `EditorCaretPainter.java`, `EditorGutterLayout.java`, `EditorGutterComponentImpl.java` |
| `jolt-git` | Git repositories: finds them, reads `HEAD`, and runs the `git` executable for status and commits, as git4idea does | `git4idea`: `GitChangesCollector.java`, `GitIndexStatusUtil.kt`, `GitRepositoryReader.kt`, `GitRepositoryCommitter.kt` |
| `jolt-workbench` | The IDE frame: main toolbar, tool window stripes and islands, editor tabs, status bar, project view | `platform-impl`: `openapi/wm/impl`, `toolWindow`, `fileEditor/impl`, `ui/tabs` |
| `jolt-syntax` | Syntax trees and highlighting: tree-sitter grammars, their rules and the color scheme keys for them. No gpui dependency | None: replaces IntelliJ's lexers, PSI and TextMate support (the keys are `DefaultLanguageHighlighterColors`') |
| `jolt-lsp` | The Language Server Protocol in two halves. The worker's starts a server, initializes and ends it, tells it what changes on the disk, and keeps it for another Jolt after one has left. The UI's syncs the open files' text, asks and collects diagnostics. No gpui dependency, nothing about any one language | `platform/lsp`, `platform/lsp-impl` |
| `jolt-env` | The login shell's environment, for the programs Jolt runs. No gpui dependency | `EnvironmentUtil.java`, `ShellEnvironmentReader.java` |
| `jolt-update` | Looks for new versions of Jolt and installs them, or puts the old one back. No gpui dependency. `docs/distribution.md` has the reasons | New, but for `ExternalUpdateManager.java` |
| `jolt-plugins` | Runs the WebAssembly plugins in `plugins/` (see Plugins below), in the project's worker. No gpui dependency | None |
| `jolt-protocol` | What Jolt and the worker of a project say to each other, defined in Protobuf. No gpui dependency. `docs/remote.md` has the plan | None |
| `jolt-remote` | Connects to servers through `ssh`, and brings them the worker. `docs/remote.md` has the plan. No gpui dependency | None |
| `jolt-worker` | Has a project's files and runs its programs, for local projects within Jolt. It is also a program for servers. `docs/remote.md` lists what it does so far. No gpui dependency | `git4idea`: `GitChangeProvider.java`, `GitStageTracker.kt` |
| `jolt-emulator` | The terminal emulator: a wrapper around libghostty-vt, which `build.rs` builds with Zig, and the numbered lines of its screen and scrollback. `docs/remote.md` has the plan. No gpui dependency | `plugins/terminal/emulator` |
| `jolt-terminal` | Terminal types shared by the client and the worker: lines, styles, key and mouse events, screen updates. No dependencies | |
| `jolt-text` | Texts of files, their encodings, search and replacement in them, and which files a text leads to, for the worker and the editor. No gpui dependency | `CharsetToolkit.java`, `FindManagerImpl.java`, `LoadTextUtil.java`, `FileReferenceCompletionImpl.java` |
| `jolt-vcs-log` | The commits of the Git log: their graph, sorting, filters, collapsed branches, labels and users. No gpui dependency | `platform/vcs-log/graph`, `platform/vcs-log/impl` |
| `jolt-util` | What both Jolt and the worker need: comparing and shortening texts, and the paths of files on this computer and on servers (`machine_path`). No gpui dependency | `StringUtil.java`, `NaturalComparator.java` |
| `jolt-command` | The `jolt` command for terminals on Windows, where Jolt itself has no console | None |
| `jolt` | The application: startup, main menu, windows | `platform-impl` startup and the main menu action groups |

## The window and its projects

A project is a `Workbench`, which draws the whole window. The window's root view is `ProjectsWindow`: it holds the workbenches of
the open projects and shows one of them. The others are not drawn but go on: they follow their files, run their language servers
and end what they were doing.

- What a window has only once, such as the focus, the main menu and the title, is for the project in front. A workbench asks
  `is_in_front` before it touches them outside of drawing.
- `OpenProjects` has the open projects, their windows and which is in front. Use it to find a project (`update_project`,
  `front_workbench`), not the window's root view, which can't be read while the window is being updated.
- A project that was open at the last start is waiting (`OpenProject::is_waiting`) until it is selected: it is in the list and has no
  workbench. What goes through all projects has to leave it out, as `update_projects` does.
- The list of the projects (`ProjectSidebar`) belongs to the root view, and the workbench in front draws it beside itself.
  IntelliJ has none: leave it out with the debug port's `sidebar none` before comparing pixels with the reference.
- Without a project the window shows `NoProject`, which has the same toolbar rows, menu and list. Most actions of the main menu are
  disabled then (`main_menu::require_project`). What must work there can't rely on a workbench.
- A repository being cloned (`Cloning`) belongs to the root view, and `NoProject` shows it while it is selected. It becomes a
  project once git is done.
- What is told after a wait goes to the project it is about (`NotificationTarget`), not to the window.

Projects on other computers are planned in [`remote.md`](remote.md).

## Plugins

Language support that LSP doesn't cover (finding a language server, its settings, requests of its
own) comes from WebAssembly plugins, never from code in the editor or the LSP client. They are
bundled for now: each folder of `plugins/` is one, and `crates/jolt-plugins/build.rs` builds them all.

- The interface is `crates/jolt-plugins/wit/plugin.wit`. It is not stable: change it as needed,
  together with the plugins.
- A plugin is a WebAssembly component without WASI. It reaches files, programs and the network only
  through the interface's `host` functions.
- Worker plugins get a fresh instance per call, with limits on work and memory.
- The [Markdown plugin plan](markdown-plugin.md) describes the first required client component,
  persistent instances, memory ownership and the boundary between plugins and native UI.
- The build compiles plugins to machine code, so the app contains no compiler. Loading plugins that
  Jolt wasn't built with will need one (wasmtime's `cranelift` feature, about 5 MB).
- On macOS, a build signed with the hardened runtime will probably need an entitlement to run that
  machine code. Check this when Jolt is first packaged.

## Planned crates

Added when their milestone starts:

- Running actions: `AnAction` implementations, `Presentation` updates and the data context, so menu
  items, toolbars and context menus do something.
- Large files: above `idea.max.content.load.filesize` (20 MB) a file is not loaded as a document but
  opens read-only in a paged, memory-mapped viewer; above `idea.max.intellisense.filesize` (2.5 MB)
  language features stay off and the file is not sent to language servers (`jolt-editor` already
  marks such documents). The editor keeps to a rope with no per-line strings for the whole file,
  and lays out and shapes only visible lines (very long lines only where visible).
- The features on top of `jolt-lsp`: language intelligence through the Language Server Protocol. Jolt does not port IntelliJ's
  language support (its PSI, indexes and language plugins); language servers provide completion, diagnostics, navigation, folding, code actions and refactorings.
  IntelliJ's UI for these is still the model: LSP results feed the same editor color scheme keys
  (`DEFAULT_KEYWORD`, `DEFAULT_STRING` and so on), gutter areas, popups and action IDs.
- Core crates (virtual file system, project model, VCS) once the UI shell stands.

Dependencies only point down the table: `jolt-theme` and `jolt-icons` have no gpui dependency, so
they stay fast to build and test.

## Syntax highlighting

Highlighting deliberately differs from IntelliJ, which uses its own lexers and PSI for some
languages and TextMate grammars for the others. Jolt parses every language with
[tree-sitter](https://tree-sitter.github.io), which needs no language server and can later serve
folding, structure and selection too. The color scheme and its keys are IntelliJ's; what gets which
key is Jolt's choice, and may be better than IntelliJ's.

- A language is an entry in `jolt-syntax/src/language.rs`: its grammar crate, file names and rules.
  The rules are the grammar's own `highlights.scm`, then `jolt-syntax/queries/<language>.scm`, where
  later rules win. `src/keys.rs` maps the rules' captures to color scheme keys.
- A `Document` carries its syntax tree. Its clones share it, edits move it along, and the next
  parse reuses it. An editor parses while drawing if that is quick, else in the background, and
  only the visible lines are highlighted.
- Take grammars and rules under permissive licenses only. Zed's own `.scm` files are GPL.
- Language servers refine the colors (semantic tokens, `editor/semantic.rs`).

## Our gpui

Jolt builds with [jolteditor/gpui](https://github.com/jolteditor/gpui), a fork of gpui, so that what gpui lacks or gets wrong is
changed there and not worked around here. What only serves to match IntelliJ, such as its text metrics, stays in Jolt.

- Each change has a branch of its own on top of gpui's `main`, or of the change that it needs, with as many commits as it needs, a test
  and a release note, as gpui asks for. Such a branch can be offered to gpui as it is, and is deleted once gpui has the change.
- `jolt` is gpui's `main` with all of these branches merged, and those of open pull requests that Jolt needs. Take only what is needed:
  open ones aren't reviewed yet, so read them first. It is the repository's default branch.
- The top of its README says what `jolt` has that gpui doesn't. Change it, in the branch `readme`, with every change merged or dropped.
- Each state of `jolt` that Jolt uses gets a tag, `jolt-YYYY-MM-DD` (with `.2` and so on for more in a day). `Cargo.toml` has its commit.
  Never move or delete a tag: older versions of Jolt are built from it.
- To update: rebase each branch on gpui's new `main`, make `jolt` anew from `main` and the branches, push them, tag it, put the commit
  into `Cargo.toml`, and run the tests. Try popups, menus and typing on macOS, Windows, Wayland and X11.

If Cargo can't fetch it by itself, use git's program: `CARGO_NET_GIT_FETCH_WITH_CLI=true cargo fetch`.

| Branch | Change |
|---|---|
| `windows-popup-focus` | On Windows, a click on a popup that was opened without the focus leaves it where it is |
| `wayland-window-shadow` | `Window::set_client_shadow`: a shadow around a window or popup on Wayland |
| `linux-corner-clip` | `Window::set_corner_clip`: rounds a window's corners on Linux, whatever is drawn in them |
| `linux-clipboard-async` | On Linux, `read_clipboard_async` doesn't wait on the main thread for the program that owns the clipboard |
| `windows-clipboard-async` | The same on Windows, where a remote desktop or a virtual machine can take seconds to answer |
| `wayland-mouse-position` | On Wayland, a window that the pointer isn't over no longer takes its place in another window for its own, with tooltips and hover styles nobody asked for |
| `linux-fixed-size-windows` | On Linux, a window that isn't resizable keeps its size, and tiling window managers leave it floating |
| `wayland-resize-at-opening` | On Wayland, a size asked for while the window opens isn't lost. The first dialog asks for the height of the title bar it finds that it has to draw |
| `cache-glyph-advances` | `TextSystem::advance` keeps what it has looked up. On Linux it read the font's tables for each character that Jolt measures |
| `generic-font-family` | `TextSystem::generic_font_family`: which family is the desktop's sans-serif or monospace font |
| `open-dialog-folder` | `PathPromptOptions::directory`: the folder that the system's open dialog starts in |
| `external-text-drags` | Text can be dragged from other programs and dropped, and dragged to them on macOS, Windows and Wayland. gpui had only files |
| `hover-filter` | `App::set_hover_filter`: where elements can be hovered. Everything beside an open menu rests with it |
| gpui's pull request [871](https://github.com/zed-industries/gpui/pull/871) | On Wayland, closing a popup closes the popups opened from it first. In the other order the desktop ends the app |
| gpui's pull request [1019](https://github.com/zed-industries/gpui/pull/1019) | `WindowKind::AnchoredPopup` on macOS and Windows. Jolt doesn't open such popups there yet |
| `x11-anchored-popups` | `WindowKind::AnchoredPopup` on X11, on top of 1019: popups that belong to a window, move along with it and get its keyboard with `Window::activate_window` |
| `wayland-popup-keyboard` | The same for the keyboard on Wayland, on top of `x11-anchored-popups` |
| `readme` | The top of the fork's README, which lists all of these |

## Milestones

See [deferred features](deferred.md) for work intentionally left out of these milestones.

1. **Frame skeleton**: themes (Islands Dark and Light), icons, the frame layout (main toolbar, stripes,
   tool window islands, editor tabs, status bar), the macOS menu bar.
2. **Actions and menus**: port the action system and the main menu, toolbar and context menu groups from
   the action XML; IntelliJ-style popup menus and the macOS keymap.
3. **Components**: trees, lists, scrollbars, splitters, tooltips, buttons, text fields, check boxes and
   combo boxes, styled from Jewel.
4. **Tool window manager**: resizing, anchors and split mode, drag and drop between stripes, maximize,
   floating windows.
5. **Editor shell**: text rendering with the Islands editor color scheme, gutter, caret, selection.
6. **Dialogs**: the settings dialog shell and the welcome screen.

## Testing the UI

To see a component by itself, or a theme on all of them, use the gallery (`cargo run -p jolt-gallery`; see
`CONTRIBUTING.md`). Its `--capture` saves pictures of every component in every state, to compare before and after a change.
It is no replacement for the comparison with the reference: it shows what Jolt draws, not whether that is right.

The tests `random_input` in `jolt-editor`, `jolt-gallery`, `jolt-settings` and `jolt` put random actions, keys and mouse input into an
editor, the gallery's pages, the Settings dialog and the window of a small project, and tell the steps if anything panics. They are short;
after a bigger change of the editor or of a component run more: `ITERATIONS=500 cargo test -p jolt-editor random_input`.
`SEED=12 ITERATIONS=1` does one of them again. For another window, `jolt_ui::random_input` does the input (feature `test-support`); see
that it can't write to anything of the user's, as the test in `jolt` does with a process of its own.

`random_text` in `jolt-syntax` asks every question about code at places of randomly edited texts, also with the tree from before the
edits. Add new questions to it. `RUNS=500 cargo test -p jolt-syntax random_text` tries more, `SEED=12` one of them again.

What ends up in a file or a commit is checked with random texts, too, against a simple model: comparisons and patches in `jolt-diff`
(`intellij_tests/random.rs`, which has `RUNS` and `SEED`), the lines ticked for a commit and reformatted lines in `jolt-workbench`
(`partial_changes.rs`, `layout_code/edits.rs`), git's staging area and saving in any encoding in `jolt-editor` (`line_status/staged.rs`,
`document.rs`), and commits and rollbacks of any files of a real repository in `jolt-git` (`random_changes.rs`).

`JOLT_WORKER_DELAY=100` makes the connection to the worker slow: each message takes 100 ms in either direction. Tests don't
wait, but let everything else run 100 times before a message arrives. Run them with it after a change of what a worker does:
`JOLT_WORKER_DELAY=200 cargo test`.

`JOLT_WORKER_DROPS=20` has the connection drop again and again, each time after at most about 20 messages. Nothing may look or work
differently, in the app or in the tests. The debug port's `worker drop` does it once, and `worker forget` has the worker forget what it
was asked for, as if its computer had started again.

See [visual parity checks](visual-parity.md) for paired GPU screenshots,
component differences, animation samples and regression baselines.

Build with the `debug-port` feature and set `JOLT_DEBUG_SOCKET` to a socket path to control a running
Jolt: `cargo run -p jolt --features debug-port` with `JOLT_DEBUG_SOCKET=/tmp/jolt.sock`. The port takes
one command per line (`move`, `down`, `up`, `click`, `scroll`, `key`, `capture PATH`, `size`; see
`crates/jolt/src/debug_port.rs`). It feeds input straight to the window and renders frames offscreen,
so it works while the screen is locked. `JOLT_SCROLLBAR_STYLE=legacy` or `overlay` fixes the scroll
bar style, which otherwise follows the system's.

Such a Jolt runs beside others with the same settings, where usually a second one hands its command line to the first. Set
`JOLT_HANDS_OVER=1` to test that.

After feature changes, rebuild and restart the development instance with the same project and
debug socket. Set `JOLT_FAKE_FULL_SCREEN=1` on test instances: windows then only claim to be in full screen, which
keeps the user's screen as it is. Set `JOLT_LOG_LINKS=1` on them, too: links and files that would open in another program
are only logged, and the instance has a clipboard and a trash of its own (the folder beside its socket, `.trash`). Set
`JOLT_BACKGROUND=1` on the debug-port build to show the initial window without requesting focus. Check that `windows` and
`size` respond and leave the instance running for manual testing. Use a separate socket for scripted input and screenshot
fixtures.

`idescale PERCENT` zooms the whole UI. All of the port's coordinates and sizes are in the zoomed UI's units: at 200 % a
frame of 1200x800 is 600x400.

For editor menus, `menubar Edit` lists the native menu (disabled actions in brackets),
`group EditorPopupMenu` lists the registered actions before filtering, and `perform ID` dispatches
an action to the focused element. Use `rclick X Y` to open the actual popup, `move X Y` to hover
a row, and `cursor` to check the pointer, which is absent from the PNG. Capture once immediately
and once after the submenu delay. Check Escape and an outside click return focus to the editor.

The local Community reference build has a separate, uncommitted `JoltInspectionPort.kt` patch.
When built with it, launch with `IJ_INSPECT_SOCKET` set to a different socket path. Use `windows`
and `use N` to target a frame, `openin PATH` to open the same fixture and `action ID` for editor
actions. For pixel comparisons use **`vcapture PATH`**, which paints through the window's GPU
pipeline (Metal on macOS). Plain `capture` and `popupcapture` use a software image and can give
different text smoothing. For a heavyweight submenu, use `popuparm I`, list `windows` again,
select the popup window with `use N`, then `vcapture` it separately. Finish with `popupclose` and
`use frame`. The inspection command `popup GROUP X Y` supplies its own action place, so check
place-dependent visibility against the source. In particular, the real editor popup hides Cut
and Copy outside selected text (`EditorCopyPastProvider`).

## Conventions

- Files ported from IntelliJ start with the original copyright line and a line naming the source:

  ```rust
  // Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
  // Modified by the Jolt authors: ported to Rust from platform/util/ui/src/com/intellij/ui/JBColor.java.
  ```

  A file ported from several sources keeps one copyright line, with the widest year range among
  them, and lists the sources:

  ```rust
  // Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
  // Modified by the Jolt authors: ported to Rust from these files in intellij-community:
  // - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt
  // - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorEmptyTextPainter.java
  ```
- Rust naming throughout, but keep IntelliJ's concepts and names where they help map code back to the
  original (`UiDefaults`, `ToolWindow`, `ActionButton`).
- Where the port deliberately behaves differently, say so in a comment.
