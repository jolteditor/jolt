# Features

This tracks the features of the IntelliJ Platform, its bundled plugins and notable third-party
plugins, and what Jolt does about each. It is filled in bit by bit.

Status values:

- **Ported:** Jolt has it, ported from IntelliJ, and everything it shows works.
- **Partial:** Jolt has some of it; the notes list what is missing or does nothing.
- **Todo:** planned but not built yet.
- **Replaced:** Jolt does it differently; the notes say how and why.
- **Unsupported:** deliberately left out; the notes say why (see also [deferred features](deferred.md)).

In the app, controls that show but don't work yet carry a dashed purple outline (the unported mark,
see [CONTRIBUTING.md](../CONTRIBUTING.md#mark-what-doesnt-work-yet)), including tool windows and
Settings pages without content; the notes below list what doesn't work.
Disabled controls carry the mark when they are disabled because Jolt lacks what they do, and the
menu bar's unported items end with "(unported)".

Notes are short bullets: **Works** (what is done), **Missing** (gaps), **Checked** (compared with
the reference build) and **Differs** (known differences that aren't gaps to fill).

Comparisons made before 2026-12-26 let parts be a point apart without saying so. Since then they don't. Compared again that way
in Islands Light: all settings pages, the main window with the Commit and Git tool windows, the Git dialogs but for Unstash and
Remotes, Search Everywhere, Find in Files, Recent Files, the Branches and File Structure popups, Go to Line and Rollback.

## Languages

What Jolt does for each language. The colors come from tree-sitter, the rest from the language's server,
which a plugin in `plugins/` names.

| Language | Colors | Server | Errors | Quick fixes | Documentation on hover | Completion and parameter info | Navigation, rename, formatting | Inlay hints | Code lenses | Folding |
|---|---|---|---|---|---|---|---|---|---|---|
| Rust | Yes | rust-analyzer | Partial: some only after a save | Yes | Yes | Yes | Partial: going to declarations, types and implementations; finding usages, also those at the caret; finding classes and symbols by name; the file's structure; renaming, extracting and inlining; reformatting files, selections and changed lines; what calls a function and what it calls. rust-analyzer can't organize imports or tell the hierarchy of types | Types and parameter names | Implementations | Yes |
| Go | Yes | gopls | Yes, while typing | Yes | Yes | Yes | Yes, with organizing imports | Parameter names, type arguments and values of constants | gopls's commands in `go.mod` | Yes |
| Python | Yes | ty and Ruff | Yes, while typing | Yes | Yes | Yes | Yes, with organizing imports and reformatting a selection | Types and argument names | Its servers have none | Yes |
| JavaScript, TypeScript, JSX, TSX | Yes | TypeScript itself, version 7 or newer | Yes, while typing | Partial: missing imports and the members of an interface, all its server has | Yes | Yes, importing what it inserts | Yes, with organizing imports and reformatting a selection. Its server can't extract, inline or tell the hierarchy of types | Types, enum values and the names of parameters that get a literal | References and implementations | Yes |
| C, C++ | Yes | clangd | Yes, while typing | Yes | Yes | Yes, adding the `#include` of what it inserts | Yes, with the hierarchy of types, switching between header and source, and reformatting a selection; clangd can't organize includes | Types, parameter names and positions in lists | clangd has none | Yes |
| HTML | Yes | Visual Studio Code's | In styles and scripts, while typing | None | Yes | Yes | Tags are renamed in pairs, files reformatted | Color squares | None | Yes |
| CSS; SCSS and Less without colors | Yes | Visual Studio Code's | Yes, while typing | Its server's: a property's closest names | Yes | Yes | Within a file, with reformatting | Color squares | None | Yes |
| JSON | Yes | Visual Studio Code's | Yes, also what the file's schema forbids | None | Yes, from the schema | Yes, from the schema | Reformatting | None | None | Yes |
| YAML | Yes | yaml-language-server | Yes, also what the file's schema forbids | Its server's | Yes, from the schema | Yes, from the schema | Anchors; reformatting | None | The schema's name, which opens it | Yes |
| TOML | Yes | Tombi | Yes, also what the file's schema forbids | Its server's | Yes, from the schema | Yes, from the schema | Into other `Cargo.toml` files and such; reformatting | Tombi's | None | Yes |
| Shell | Yes | bash-language-server | With ShellCheck installed | With ShellCheck installed | Yes, a command's manual | Yes, also commands on the `PATH` | Going to functions and variables, usages, renaming; reformatting with shfmt installed | None | None | Yes |
| C#, Java, Ruby, PHP | Yes | None planned yet | No | No | No | No | No | No | No | Yes |
| XML, Markdown | Yes | None planned yet | No | No | No | No | No | No | No | Yes |
| Kotlin, Swift, SQL, Dockerfile and others | No | None planned yet | No | No | No | No | No | No | No | By hand |

Live templates: IntelliJ's own in Java, Python, shell and HTML; Jolt's own in Rust, Go, JavaScript, TypeScript, C, C++ and C#;
the other languages have none yet, but templates can be written for them ([Live templates](#live-templates)).

Postfix templates: IntelliJ's own in Java and Python; Jolt's own in Rust, Go, JavaScript, TypeScript, C, C++ and C#
([Postfix templates](#postfix-templates)).

Commands after a dot: commenting, deleting and surrounding in every language with colors; fixes, renaming and the like where
there is a server ([Commands after a dot](#commands-after-a-dot)).

- **Rust:**
  - While typing: the errors rust-analyzer finds itself, such as syntax errors.
  - Only after a save: what `cargo check` finds, such as borrow checker errors and most warnings. It
    reads the files on the disk. Those already shown move along with unsaved edits.
  - Accepted for now. Saving when idle ([Autosave](#autosave)) shows them sooner, at the cost of writing
    half-finished code. Checking unsaved text in a folder of links to the project's files worked in a
    trial with `cargo check` alone; it isn't built.
- **Go:** gopls checks unsaved text itself, so it doesn't have Rust's limit. Jolt finds it on the `PATH` or where
  `go install` puts it, and otherwise offers to install it.
- **Python:** ty knows the types and names, Ruff checks style, reformats and organizes imports; both check unsaved
  text. Jolt takes them from the project's `.venv`, the `PATH`, or where uv and pipx put programs, and otherwise
  offers to install them with uv, pipx or Homebrew. Not supported yet: Pyright, basedpyright and Pyrefly in ty's
  place, notebooks, and environments in other places than `.venv` (ty looks for those itself).
- **JavaScript and TypeScript:** TypeScript 7 has a language server of its own (`tsc --lsp`), which checks unsaved text.
  Jolt takes it from `node_modules` in the project's folder, else from the `PATH`, and otherwise offers to install it
  with npm. A project on an older TypeScript is checked by the one on the `PATH`. Not supported yet: the servers
  around older versions (`typescript-language-server`, `vtsls`), a `node_modules` that is only in a subfolder,
  ESLint, Biome and Prettier, Vue and Svelte.
- **C and C++:** clangd, from the `PATH` (also as `clangd-19` and the like) or Apple's command line tools. Elsewhere Jolt
  offers its download page. clangd needs to know how the project is built: a `compile_commands.json` in the project's folder
  or its `build` folder, which CMake writes with `-DCMAKE_EXPORT_COMPILE_COMMANDS=ON`, or a `compile_flags.txt`. Without
  one, it doesn't find a project's own headers in other folders, and Jolt doesn't say so. Without a `.clang-format`,
  Reformat Code uses LLVM's style, which indents by 2. Headers (`.h`) are colored as C++. Not supported yet:
  Objective-C, CUDA.
- **HTML, CSS and JSON:** Visual Studio Code's servers, which the npm package `vscode-langservers-extracted` has as programs.
  One offer installs all three. JSON files with a known name, such as `package.json` and `tsconfig.json`, have a schema from
  schemastore.org or the tool's own site, which the server downloads when such a file is open; a file's own `$schema` counts
  too. Not supported yet: the rest of schemastore.org's catalog, schemas chosen by the user, completing the names and versions
  of packages, class names across HTML and CSS files, Emmet.
- **YAML:** yaml-language-server, from npm. It finds schemas in schemastore.org's catalog by itself.
- **TOML:** Tombi, from npm, or as installed with Homebrew, uv and the like. It has the schemas of `Cargo.toml` and
  `pyproject.toml`, and asks crates.io and PyPI for versions.
- **Shell:** bash-language-server, from npm, for sh and Bash. Without ShellCheck it finds hardly any errors, and without shfmt
  Reformat Code does nothing; Jolt doesn't say so or offer them yet. Not supported: zsh, scripts without an extension.

More on each part: [Syntax highlighting](#syntax-highlighting), [Errors in the editor](#errors-in-the-editor),
[Completion](#completion), [Quick fixes](#quick-fixes-and-context-actions), [Language server client](#language-server-client).

## Platform

`intellij-community/platform`, Apache 2.0.

### Frame and UI

| Feature | What it is | Status |
|---|---|---|
| [New UI and Islands themes](#new-ui-and-islands-themes) | The default look: themes, icons, frame layout | Partial |
| [Actions, menus and keymaps](#actions-menus-and-keymaps) | Action system, main menu, context menus, shortcuts | Partial |
| [UI text metrics](#ui-text-metrics) | How wide UI text is and where its glyphs go | Partial |
| [Popup windows](#popup-windows) | The windows of heavyweight popups and undecorated dialogs | Partial |
| [Message dialogs](#message-dialogs) | `Messages` dialogs as `AlertMessagesManager` shows them | Partial |
| [Text fields](#text-fields) | Single-line fields and search fields | Partial |
| [Keyboard focus](#keyboard-focus) | Focus rings, Tab order and keys on controls | Partial |
| [Help tooltips](#help-tooltips) | The tooltips of buttons, stripe buttons and status widgets | Partial |
| [IDE tooltips](#ide-tooltips) | Custom tooltips of components (`IdeTooltip`) | Partial |
| [Got It tooltips](#got-it-tooltips) | One-time hints pointing at a control (`GotItTooltip`) | Partial |
| [Expanded item hints](#expanded-item-hints) | A cut-off list, tree or table item shown whole | Partial |
| [Trees](#trees) | The shared tree (`jolt_ui::tree`, `DefaultTreeUI`) | Partial |
| [Speed search](#speed-search) | Typing over a tree to find its rows | Partial |
| [Scroll bars](#scroll-bars) | macOS scroll bars (`MacScrollBarUI`) | Partial |
| [Main toolbar](#main-toolbar) | Project, branch and run widgets | Partial |
| [Tool windows](#tool-windows) | Stripes, islands, docking, floating, drag between stripes | Partial |
| [Navigation bar](#navigation-bar) | The path to the current file or symbol, with each step's contents a click away | Partial |
| [Status bar](#status-bar) | Widgets, encoding and line separator | Partial |
| [Notifications](#notifications) | Balloons for events and errors | Partial |
| [About](#about) | The version, the build and the system, and what Jolt is made with | Partial |
| [Crash reports](#crash-reports) | What happened, a report for GitHub, and a restart | Partial |
| [Log file](#log-file) | What Jolt logs, and Show Log in Finder | Partial |
| [Opening from outside](#opening-from-outside) | The `jolt` command, the Finder and the Dock, and one Jolt for all of them | Partial |
| [Trusted projects](#trusted-projects) | Safe mode, and the question that ends it | Partial |
| [Recent projects](#recent-projects) | Opening and switching projects | Partial |
| [Compact mode](#compact-mode) | Denser toolbars, tabs and tool windows | Partial |
| UI font | Custom UI font and size | Ported |
| [Editor color scheme](#editor-color-scheme) | Editor colors apart from the theme's | Partial |
| [Sync theme with OS](#sync-theme-with-os) | Switching between light and dark with the system | Works |
| [Quick Switch Scheme](#quick-switch-scheme) | Popups that change the theme, colors, keymap, view and layout (⌃`) | Partial |
| [Presentation Assistant](#presentation-assistant) | Popups that name each action and its shortcuts | Partial |
| Tree indent guides and smaller indents | Tree appearance options | Ported |
| Tool window layouts | Side by side, widescreen, sizes; named layouts | Ported (see [Tool windows](#tool-windows)) |
| Tool window names | Names under stripe icons, bars resized by dragging | Ported (see [Tool windows](#tool-windows)) |
| Project colors and full path in title | Toolbar tint per project, full path in the window title | Ported (see [Main toolbar](#main-toolbar)) |
| Different tool window background | Separate background for tool windows | Ported |
| [Zoom IDE](#zoom-ide) | Scaling the whole UI | Partial |
| Switcher | Ctrl+Tab popup of files and tool windows | Partial (see [Recent files and locations](#recent-files-and-locations)) |
| Zen, distraction-free and presentation modes | Alternative frame layouts | Ported, gaps in [View modes](#view-modes) |
| Welcome screen | Project list before a project is open | Partial, Jolt's own: see [This computer's home](#this-computers-home) |

#### New UI and Islands themes

- **Works:**
  - Islands Dark, Islands Light, Islands Darcula and High Contrast, which is based on Islands Dark.
  - A saved setting that names an older theme opens the Islands theme of the same brightness.
- **Left out on purpose:** the themes without islands (Dark, Light, Light with Light Header, Darcula). Their files stay as the
  parents of the Islands themes, and their editor color schemes can still be chosen.

#### Excluded folders

- **Works:**
  - What a `.analysisignore` file names, in any folder, or IntelliJ's default lines (`target`,
    `node_modules`, `.venv`...) in a project without one, and the modules' `excludeFolder`s.
  - No search looks in them, All Places included. The Directory scope does, for a folder in one.
  - Other [worktrees](#the-list-of-projects) of the repository inside the project's folder, as agents make them in `.claude/worktrees`.
    The Project view leaves them out, with the folders that have nothing else in them, and the Commit window doesn't list them as
    unversioned. Jolt's own: IntelliJ takes them for files of the project.
  - Mark Directory As, Mark File As: Excluded adds a line, and a new file gets the defaults first,
    with the balloon. Cancel Exclusion selects the line, or takes out the `excludeFolder`.
  - The Project view: the folder's icon, the mark on a file's, the rows' color, Excluded Files in
    the options menu.
  - Settings, Default Exclusions: adding, editing and removing lines, by buttons and keys, with the
    errors' balloons. Cancel Exclusion opens it at a default line, highlighted.
  - The tint on editor tabs of excluded files and of files outside the project.
  - The banner over a `.analysisignore`, until it is closed once.
- **Missing:**
  - Excluded for the project's own folder (it goes in the module's file).
  - Worktrees of a repository that isn't the project's folder itself, but one below it.
  - Highlighting a `.analysisignore`, and the defaults for one made empty.
  - The color of Non-Project Files in the Commit tree and lists such as Recent Files.
  - Edits to an open `.analysisignore` count only once it is saved.
  - The rest of Mark Directory As: Sources, Test Sources, Resources and Generated Sources Root.
- **Checked** (against the reference build):
  - Dark: the menus' entries, the icons and the rows' color.
  - Dark and light: tabs (plain, hovered, selected, without the focus), the banner (wide, narrow, over
    the find bar) and the settings page (each state of its field, the balloons, the highlight).
  - In Jolt only: cancelling, the new file's text, closing the banner, saving the lines.
- **Not checked:** compact mode; the buttons' and the banner's tooltips against the reference.
- **Differs:**
  - Names are compared regardless of case on macOS and Windows; IntelliJ asks the volume.
  - The tint is one step of 255 lighter in the light theme: Java2D rounds blending down.

#### Actions, menus and keymaps

- **Works:**
  - Menus come from IntelliJ's action groups, with per-place texts (`<override-text>`).
  - macOS: the system's menu bar. Its entries hide, disable and name themselves by the focused editor, tool window, file and
    repository; compact menus (View, Tools) leave out what is disabled.
  - Windows and Linux: the menu button in the window's header, or in the main toolbar where the system keeps its title bar
    (tiling window managers). It unfolds the menu bar over the header with its first menu open.
    - Settings | Appearance, View | Appearance | Main Menu and the toolbar's context menu move the menus' names into the toolbar,
      as many as have room with the others under the button, or into a row of their own above it.
    - Mouse: a click opens and closes a menu, moving to another name opens that one, a click elsewhere closes it.
    - Keys: Alt with a menu's letter or Alt+\ (`MainMenuButton.ShowMenu`), the arrows, Enter, Space, Escape, letters in the open
      menu. On Windows Alt alone selects the first name, or closes the menu that is open, a context menu too.
    - Settings…, Check for Updates…, About and Exit are in File and Help, as macOS has them in the application's menu.
  - Menus underline their letters, but on macOS only if the option is on.
  - A toggle with an icon of its own shows it framed while it is on, in the main menu on Windows and Linux. Context menus, and all menus
    without icons, have check marks instead.
  - A menu taller than the screen is as tall as that and scrolls: by the wheel, and with the mouse at its top or bottom edge.
  - Recent Projects, the open projects in the Window menu, Close (All, Other) Projects, Next and Previous Project Window.
  - File Properties: read-only, BOM and line separators, for the open file or files and folders of the Project view.
  - Actions that name themselves in code have their names (`scripts/action-texts.py`), so Find Action and the keymap list them.
  - Shortcuts read as on each system: symbols on macOS, "Ctrl+Alt+S" elsewhere. The empty editor's hints take theirs from
    the keymap.
  - Copy Path/Reference's popup (`CopyReferencePopup`): each item with its shortcut and what it
    copies, one path to a line for several files, under the selected row or in the middle of the
    tab.
- **Works:** the main menu of a window in full screen on Windows and Linux: a strip 2 points high at the top edge that unfolds over the
  toolbar while the mouse is over it or a menu is open, with a clock and a button to leave full screen (`floating_menu_bar.rs`). Alt with a
  menu's letter, or Alt alone on Windows, unfolds it at once. A press on the row under the names opens the name over it.
  - **Checked:** its looks against the reference's component in both Islands themes: unfolded, a hovered name, the hovered button, four
    times of the day and four steps on its way. In the app on macOS in the looks of Windows and Linux, in a window that only claims to be in
    full screen: the mouse, a menu, the letters and the button.
  - **Not checked:** a real full screen on Windows and Linux, Alt alone there, and how the bar moves beside the reference.
- **Checked:** the main menu's entries, texts and states with a Java file, a text file and the Project view
  focused. The Copy popup from the main menu, its place and texts.
- **Checked:** on Windows, the unfolded menu bar and the File, Edit and Build menus against the reference: the bar, the
  popups' and a submenu's places, the names, the rows and the keys. Only the text's smoothing differs. Not the light theme, other
  scales or Linux.
- **Checked:** on Windows, the menus' names in the toolbar and in their own row, with the toolbar and without, against the
  reference: places, colors, hovered and with a menu open, how many have room at two widths, the setting and both menus with it.
  Only the text's smoothing differs. In the Dark and Light themes only the row above the toolbar. Linux follows the source, looked
  at on macOS in its look.
- **Checked:** the Project view, editor, editor tab, gutter, Commit tree, Git log, tool window
  (gear, header, tab) and stripe menus list the reference's entries, apart from plugins Jolt
  replaces (Java's Analyze and Copy Classes, Kotlin Script).
  - The Copy popup's texts, to the pixel. Its place for a tab follows the source, not compared.
- **Missing:**
  - The status bar's "... has been copied", and paths from a source root. The Copy popup's Copy Reference is
    the path and line, never a symbol's name. Its Toolbox URL is left out on purpose.
  - Repair IDE on File in the Project view menu.
  - Mark Directory As's source roots are listed but marked.
  - Where the main menu is (`MainMenuDisplayMode`) changes at once, where IntelliJ keeps parts of the old layout until it is
    started again and on Linux asks for that. With all names in the header, Right on the last and Left on the first go around.
  - Actions and groups that name themselves in code, as they show, have no letter underlined.
  - Main menu: File > New has no Project…, Get from Version Control… or file templates.
  - Main menu: 190 of 381 items are enabled with a text file open (none in Help, Run, Tools).
  - Main menu: actions on files use those of the Project view, the navigation bar, the Commit and Structure tool windows
    or the editor, not those shown in a comparison or in Git's log.
  - Main menu: Copy in Find, Hierarchy and Problems works by shortcut but shows disabled.
  - Find Action: popup groups (Line Separators), the "Show … Widget" toggles, inspections, intentions and settings.
    About 60 actions that name themselves in code have no name yet.
  - File Properties: Associate with File Type; line separators skip IntelliJ's ignored files only by name.
  - Merge All Project Windows, grouped recent projects and Manage Projects….
  - The Keymap page's gaps are under [Keymap page](#keymap-page).
  - Shortcuts with Shift and a digit or sign work on a US keyboard layout only.
- **Differs:**
  - Jolt knows languages the reference treats as plain text (`.rs`), so Refactor This, Rename,
    Safe Delete on folders and the breadcrumbs' place differ until language support decides them.
  - Override File Type shows where the reference offers Associate with File Type.
  - The Build menu stays hidden, as the platform's does (its actions are the Java plugin's).

#### UI text metrics

- **Works:**
  - UI text is laid out as IntelliJ's (`jolt_ui::integer_metrics`, `java_string_width`), chosen
    from the main screen (`AppUIUtil.adjustFractionalMetrics`) at start and again with every theme, UI font and zoom
    (`LafManagerImpl.updateUI`):
    - 1x: integer metrics, each glyph advance rounded.
    - Retina (macOS): fractional metrics, the line rounded as `FontMetrics.stringWidth` rounds it.
    - Off macOS: integer metrics.
  - A window on another screen keeps the main screen's metrics, as in IntelliJ.
  - Above 1x, glyphs sit on whole device pixels and raster icons scale by nearest neighbor, as
    Java2D does.
  - `SimpleColoredComponent` text is as wide as its `TextLayout` (`java_text_width`).
  - Strokes snap to pixel centers as Java2D's stroke control does (`java2d::StrokeControl`).
- **Checked at 2x:** main toolbar widgets, Settings tree and Appearance page, log graph and label
  tags, balloon outline, Search Everywhere header, diff dividers and gutters, editor glyph weight,
  Islands Light frame, Project and Git log headers and rows, Date popup, Select Period dialog and
  calendar.
- **Checked at 1x:** the texts of the main window, the Settings tree and Appearance page, and Git's dialogs are on IntelliJ's baselines.
- **Differs:** a glyph can be up to a device pixel off and its stems softer (see fork-candidates,
  DPI and scaling).
- **Checked** (in Jolt only, `mainscreenscale` of the debug port): another main screen counts from the next zoom on, and the text is
  the same as before once the first one is back.
- **Not checked:** a real screen at 1x plugged in or out.

#### Linux: Wayland and X11

- **Works:**
  - Jolt runs on the desktop's own display server, on X11 with `WAYLAND_DISPLAY` empty.
  - A popup belongs to the window that it opens from, which has the keyboard for it ([our gpui](architecture.md#our-gpui)): typing in it,
    input methods, the focus going back as it closes, and closing as another program becomes active.
  - On Wayland popups stay in their frame (`WaylandUtil.getValidBoundsForPopup`) and the desktop moves one that would leave the screen.
    They have round corners with a border (`bordered_scene.rs`), which the Java runtime draws there.
  - Popups move with the mouse on X11 (`WindowCell::start_window_move`), and are resized with it on both.
  - The window's name and icon in the dock.
  - On Wayland windows and popups have the shadow that the Java runtime gives IntelliJ's (`frame_shadow`): darker for the active
    window, none for a maximized one or in full screen, and clicks in it go to what is behind. On X11 IntelliJ's window has none either.
  - The project's windows have round corners, as GNOME's own do (`window_header::corner_radius`), but not beside the screen's edges;
    on Wayland dialogs too. On X11 those have the desktop's frame. IntelliJ's are square ([why](fork-candidates.md#square-windows-on-linux)).
    The line around them is that of popups, fainter than IntelliJ's in the dark themes
    ([why](fork-candidates.md#the-line-around-windows-on-linux)).
  - Dialogs, the settings, Find in Files and floating tool windows belong to the window that they open from, as a `JDialog` does
    (`owned_window::kind`): they stay above it, and tiling window managers let them float. Alerts keep their size, so those float too
    when they come before the first project.
  - Find in Files and alerts have no title bar of the desktop's (`setUndecorated`). They have the corners of popups.
  - A program that owns the clipboard and doesn't answer holds up nothing as a window becomes active, a menu for up to 0.3 seconds, and
    pasting for up to two (`ClipboardSynchronizer`). Checked on Windows 11 too, with a program that takes four seconds to answer: a
    button reacts within 0.2 seconds of a click into Jolt, where it took four or more before.
  - A project's first window is no larger than the screen (`IdeProjectFrameAllocator.setDefaultSize`), nor is a saved one
    (`FrameBoundsConverter`). GNOME maximizes large ones, and once restored they are partly behind the dock, as IntelliJ's are.
  - A maximized window opens maximized again, and goes back to the size it had before (`FrameInfo.extendedState`).
- **Missing:**
  - The title bar that the Java runtime draws for dialogs on Wayland: light or dark as the desktop is, with round corners at the top and
    the title in the middle. Jolt's dialogs have the header that they have on Windows.
  - Moving a popup on Wayland, by the mouse or by Jolt. gpui can only open it again elsewhere, as Jolt does for completion and
    documentation.
  - Resizing a popup from its left or top edge on Wayland: the opposite edge moves instead.
  - Popups that reach over the frame's edge on Wayland. IntelliJ only has their top left corner in the frame, and the desktop keeps the rest
    on the screen; Jolt's are in the frame with all of them.
  - Find in Files' height on Wayland doesn't count the desktop's panel: on a screen 800 pixels high its buttons are under that in KDE.
  - Sway tiles Jolt's dialogs where Jolt runs on X11, which it does only with `WAYLAND_DISPLAY` empty: Sway goes by the window's type there.
  - The faint shadow that GNOME gives IntelliJ's popups on X11. It has none for windows that can be transparent, as gpui's are. The corners
    are square there, as in IntelliJ.
  - A place that Search Everywhere was moved to on X11 isn't right on Wayland, where places count from the frame, and the other way round.
- **Checked** in Ubuntu 26.04 (GNOME, ARM) with a real mouse and keyboard, on Wayland and X11: the main menu with a submenu, a context
  menu, a tooltip, the branches popup with its step, Search Everywhere, Recent Files, Find in Files, completion, the settings with a
  combo box. Typing in them, composing a letter with Ctrl+Shift+U, Escape, and typing in the editor after each. On X11 moving those
  popups, and resizing the branches popup and Search Everywhere. On Wayland also a cut-off tree row's hint, dragging a tab, a maximized
  window and a status bar popup in the corner.
- **Checked** the same way in KDE Plasma 6 (on Wayland, and X11 through Xwayland), Sway 1.11 and Hyprland 0.53: the popups, typing in them
  and in the editor after each, the settings, Find in Files, an alert. In KDE also minimizing, maximizing by the button and by a double
  click, dragging a maximized window loose, a half and a quarter of the screen, and KDE's window buttons.
- **Checked against IntelliJ** (Islands Dark): the line around the window on both, and on Wayland the shadows of the active and the inactive
  window, a dialog, a popup, and a window beside another half of the screen, pixel by pixel over a white window. That was before the
  corners were round and the line got its own color.
- **Checked enlarged:** the round corners of the project's window on Wayland and X11, of the settings and of a menu, over dark and white.
  The line around the project's window and the settings on Wayland, in Islands Dark and Light: the theme's color, also in the corners.
- **Not checked:** the rest against IntelliJ, scaled screens, input methods of other languages, IntelliJ on those
  desktops, and a graphics card: the virtual machine's own 3D driver crashes when Jolt draws its first frame, and with OpenGL there icons
  are in the wrong places.

#### Popup windows

- **Works:**
  - Every popup is a window of its own, with the system's shadow and the corners and border JBR
    gives it: menus, list popups, name popups, validation popups, help tooltips, a toolbar's
    overflow, the stripe's drag image and its tip, Search Everywhere, message dialogs.
  - Menus, tooltips and a toolbar's overflow never take the focus.
  - The owner stays active under its popup (window buttons, rows, stripe button), its fields and
    trees lose the focus.
  - They open at whole positions. At a fraction macOS made the window a pixel larger than its content.
  - A list popup without rows has room for ten and a half, 256 wide, and says Nothing to show.
  - A press on the button, link, widget or field that opened a popup closes the popup and doesn't open it again.
  - A toolbar's overflow starts at the toolbar's left edge, in a tool window on the right it ends at its right edge.
  - The buttons at a toolbar's right end (Expand and Collapse All) keep their place however narrow it gets, over those at the left.
  - On Windows 11 the system rounds popups, message dialogs and drag images, and draws the popup's border in its color (DWM).
- **Checked on screen against the reference:**
  - Name popup with its error, branches popup: bounds, in Islands Dark and Light.
  - Stripe drag image, its tip, a toolbar's overflow, a button's tooltip (Islands Dark).
  - Find in Files' menu and Copy popup.
  - A list popup without rows (Islands Light): its size with and without a title, and where its text is.
  - Where the overflow of the Commit window's toolbar opens with the window docked on the right.
  - Where the popups of the line separator and the encoding open, over the status bar (Islands Light and Dark).
- **Checked** in Windows 11 (ARM) with a real mouse, not against the reference: the main menu and a tree's context menu (a click on an
  entry, dragging to one, a click outside), the main toolbar's popups, Search Everywhere, Find in Files, the settings. They open where
  they should, without a white flash. The frame is moved and resized, and opens again where it was.
- **Missing:**
  - Dragging a name popup, and a real mouse on menus on macOS, are unchecked.
  - Active popups show macOS's brighter key-window rim (`47494F` vs `43454B`); unchecked against an
    active reference.
  - Light themes are checked only for the popups named above.
- **Checked** too, on screen in both themes: where the popups for the file path, a bookmark and the encoding open at the caret, and over
  its line where there is no room below.
- **Not checked:** the corners and the border on Windows 11, so far only compiled.

#### Message dialogs

- **Works:** icon, title, wrapped message, "do not ask" check box and buttons, sized and placed as
  `AlertDialog` does; mnemonics size the buttons; the dialog widens to its buttons; focus, Tab,
  Space, Enter, Left and Right, the shortcut of Close (⌘W, Ctrl+F4), as in every dialog; dragging by the panels. A message of over seven lines or 326 letters scrolls in a pane as tall
  as eight; the links of one in HTML open in the browser. The title and the message are Tab stops, and can be selected and copied, one
  at a time.
- **Checked on screen:** the Checkout alert and the Remove Remote question, placement included.
- **Checked** against the reference, light and dark: a message of 20 lines and one with a link; the size of 16 others.
- **Missing:**
  - Pages for the [help](#help-of-dialogs).
  - Fallback-font measuring off macOS.
  - The File Cache Conflict and Move confirmations aren't ports (their texts and options differ).

#### Letters of controls

- **Works** (`mnemonic.rs`, `MnemonicHelper`): Alt and the letter in a control's text, on macOS also ⌃⌥, press buttons, option buttons,
  check boxes and radio buttons of dialogs, the settings, the commit tool window, Search Everywhere, Find in Files and the replace bar.
  - The key going down gives the control the focus, the key going up presses it. Of two with the same letter the one shown last has it.
    A disabled one has none, and the character isn't typed.
  - A label's letter leads to the component after it.
  - Buttons and check boxes underline the letter while Alt is held, labels always, but not on macOS.
  - Enable mnemonics in controls (Appearance) turns them off.
- **Checked** against the reference, light and dark: buttons, check boxes and radio buttons with and without Alt, and what each key does
  in a panel. With keys as macOS sends them: the replace bar.
- The titles of tabs have no letters in IntelliJ either: only its painting would know them (`getDisplayedMnemonicIndexAt`).
- **Not checked:** labels' lines (Windows and Linux only); a real keyboard on Windows and Linux.

#### Help of dialogs

- **Works** (`help_topics.rs`, `HelpManager`): each dialog and page of the settings has IntelliJ's topic; one without its own takes
  that of the page or group above it. The help button, Context Help's shortcut and the Help key open it. The button takes the focus,
  with its ring and tooltip: after the content in dialogs, last in messages.
- **Missing:** the pages. Nothing says yet where a topic's page is, so the button does nothing and is marked. Help in the main menu.
- **Checked** against the reference in Islands Light and Dark: the button with and without the focus, its place in the Tab order, the
  topics of the settings' pages.

#### Dialog windows

- **Works** (`DialogWrapper`):
  - Dialogs are resized and their content stretches with them. Each has a least size, which follows what it shows, its error
    line included. The close button cancels.
  - Most remember their place, and their size once changed: Commit's Rollback, the Git dialogs, Settings, Paste from History,
    Edit Template Variables.
  - A dialog opens over the window it was opened from. From one that leaves the other windows usable (Save as Live Template), it
    opens over the main window.
  - Merge, Pull and Rebase fit their height again when an option is added or taken away.
  - Popups that would leave the screen are moved or made smaller (`popup_window::fitted`).
  - The buttons are in each system's order (`ButtonOrder`): Cancel, Apply, OK on macOS; OK, Cancel, Apply on Windows and Linux.
  - Enter presses the default button, but on Windows and Linux the button with the focus. In a spinner with an edited number, the
    first Enter only takes the number, and on Windows and Linux the first Escape takes it back. In a date field too.
  - Copy, Move, Rename, New Branch, Rename Branch, Checkout and the date filter: the fields take what the window has more. A long
    branch name opens Rename Branch and New Branch wider.
- **Checked** against the reference: least sizes of ten Git dialogs, and of Copy, Rename, Delete, New Branch, Rename Branch (with names
  of three lengths, with and without an upstream), Checkout and the date filter, those seven and Move also as opened and enlarged; each
  option of Merge, Pull and Rebase added and removed; the remembered places of eight, with Unstash, Edit Template Variables and the
  Live Templates page opened alone; on Windows, the order of the settings dialog's buttons.
- **Differs:** Move's least height is 2 points more, as its path field doesn't get lower.
- **Not checked:** a second display; on Windows, the other dialogs' buttons, whose order follows the source.

#### Editable tables

`editable_table.rs` in `jolt-ui`; used by File Nesting and Edit Template Variables.

- **Works:**
  - A press, F2 (or the keymap's shortcut for editing in tables) or typing edits a cell; Enter, F2, Tab, the arrows and a press
    elsewhere keep the text, Escape gives the old one back.
  - Enter in the table itself presses the dialog's button. Where the table or tree has an Edit button (Git Remotes, Postfix
    Completion), it edits the selected row.
  - The Up, Down and Remove buttons take all the selected rows. In File Nesting several can be selected.
  - Page Up, Page Down, ⌃Home and ⌃End in every table; with ⇧ they and the arrows select several rows where that is allowed.
  - Cells with a list of values, which opens below the cell by one or two clicks or F2, with icons and lines between its values. A
    press closes it, on its own cell without doing anything else.
  - Cells whose list opens over them by one click (`CellList::over_cell`, `JBComboBoxTableCellEditorComponent`), which nothing uses yet: the
    list has the focus and a tick at the cell's value, and can be made at least as wide as the cell. The cell is empty meanwhile.
  - Cells edited in combo boxes (`CellCombo`), whose values are chosen only or typed too. A box has a border that shows the focus, or what
    is wrong with the value, or none (`ComboBoxCellEditor`). One click on a cell to choose in opens the list, on one to type in only at
    the arrow. Choosing a value ends the editing: a press on it, Enter or Space, a letter, Home, End and the page keys. Down opens the
    list, Tab goes on to the next cell. Edit Template Variables has them, without a border.
  - Cells whose text has an error or a warning: its icon at the right, its message above the cell under the mouse; while it is edited
    also a red or yellow frame, until the text changes.
  - Cells with check boxes; the grid, the border of the cell with the focus, the hint of a cut-off
    cell; a table that is turned off.
  - Dragging over the rows selects the one the pointer gets to, or all up to it where several can be selected; past the top or
    bottom edge the table scrolls on, faster farther away.
  - A table whose rows open into editors with several fields (`row_table.rs`), which nothing uses yet: a press, Enter, F2 or a letter
    opens a row, which grows to the editor's height. Tab goes round the fields; Enter closes the row and selects the next one; the
    arrows up and down open the next one where the field doesn't take them; the field that had the focus gets it in the next row
    too; Escape gives up what was entered, and removes an empty row; the focus going elsewhere keeps it.
  - Entries to tick (`order_panel.rs`, `OrderPanel`), which nothing uses yet: check boxes in a narrow column, with or without a name
    over them. Space ticks all the selected entries, or clears them if all are ticked, and does nothing if one of them can't be
    changed. An entry can be painted by its owner.
  - Edit Template Variables: a row dragged onto another one changes places with it. A line shows where, the table scrolls near its
    edges, Escape ends the drag, and the setting that asks for ⌥ holds for it too (`row_dragging.rs`).
- **Checked** against the reference: both dialogs in every state above, dark; File Nesting also light and compact; its error message
  before and after it is corrected; Git Remotes. The same pixels.
- **Checked** too, in both Islands themes: the list over a cell, its two widths, and the cell with and without it; the entries to tick, several selected, with a header, after Space, and a check box with the
  focus: the same pixels. **Not checked:** the border of such a check box on Windows and Linux, which is the theme's there.
- **Checked** too, in both Islands themes: combo boxes in cells, both kinds with and without a border, with the focus, an error and a
  warning, in low and high rows, and their lists: the same pixels. A test has the reference's answers to the keys and to presses.
- **Checked** too, in both Islands themes: cells with messages and with lists, selected, focused and edited, the lists themselves and
  where the messages are. The same pixels.
- **Checked** too, in both Islands themes: rows that open into editors, closed, selected and open: the same pixels. A test has the
  reference's answers to the keys and to presses.
- **Differs:**
  - Escape in a combo box in a cell gives the old value back, where in IntelliJ it closes the dialog (see fork-candidates). A value that
    isn't among those to choose stays until another is chosen; IntelliJ shows the first one instead, and sets it.
  - While a row opens, its fields are cut off at the row's end; IntelliJ squeezes them.
  - A cell whose list is open keeps its text; IntelliJ's sometimes goes blank (see fork-candidates).
  - In File Nesting IntelliJ leaves OK grey after an error for good; Jolt enables it once the error is gone.
  - After Reset to Default with no rows left, IntelliJ's Remove button stays enabled.
  - The focused check box cell has the border of the other cells; IntelliJ on macOS shows one from Java's own look.
  - Space ticks the focused check box; in the reference it did nothing.
- **Checked** against the reference: the line in both Islands themes, its place at each row; the rows that a drag in one-row and
  several-row tables selects, inside the table, beside it and below it.
- **Missing:** File Nesting's default rules, which IntelliJ's plugins supply.
- **Not checked:** dragging rows with a real mouse; a list and a message at their cell on screen; the page keys in each table (a unit test has the reference's rows and scroll
  places).

#### Table headers

`table_header.rs` and `table.rs` in `jolt-ui`; every table with a header has them: Edit Template Variables, File Nesting, Git
Remotes, Actions on Save. The Git log has no header and drags its columns over its rows.

- **Works:**
  - Dragging a name moves its column; past half of the next one the two change places. Actions on Save's columns stay.
  - Dragging an edge resizes the column left of it, within its limits; the columns after it share the difference.
  - A double click on an edge fits the column to its widest cell, and to its name when it is that wide already.
  - The resize cursor at the edges. A press leaves the focus and a cell being edited; a drag ends the editing.
  - The arrows, Tab, Home and End go through the columns as they are shown.
  - Any mouse button drags.
  - A click on a name sorts the rows by its column, and another click turns them around, where a table allows it
    (`table_sorting.rs`). An arrow shows the column and the direction. The selection stays with its rows, and new and changed rows
    take their places. No table in Jolt sorts yet, as the ones it has don't in IntelliJ; the gallery shows it.
- **Checked** the arrows, sorted either way, turned off and in a narrow column, in both Islands themes; the order, the selection and
  the clicks that sort: the same as the reference.
- **Checked** beside the reference in Edit Template Variables and Actions on Save: widths and order after each step, the pictures
  while a column is dragged, the cursor, a drag during editing, F2 after it.
- **Differs:** in IntelliJ a double click sometimes does nothing; in Jolt it always fits the column.
- **Works:** Tab, ⇧Tab and ⇧Enter go from cell to cell, round and round, or through the selected rows' cells if there are several;
  Left, Right, Home and End go along the row; ⌃Tab leaves the table in a dialog. The cell with the focus has a frame.
- **Works:** the keymap's shortcuts for the caret (`TableActions`): on macOS ⌃N and ⌃P as Down and Up, ⌃F and ⌃B as Right and Left,
  ⌥← and ⌥→ to the first and last cell, ⌘↑ and ⌘↓ to the first and last row.
- **Checked** the keys against a plain table in the reference, in a unit test: Tab, ⇧Tab, Left, Right, End, from no cell, at the
  ends and with two rows selected; Home, End, Enter and ⇧Enter. ⌃Tab and ⌃⇧Tab in the Git Remotes dialog.

#### Tabbed panes

`jolt_ui::tabbed_pane` (`JBTabbedPane` with `DarculaTabbedPaneUI`), as the Islands themes draw it. Search Everywhere's tabs are one
without a page (`TabbedPaneHeader`).

- **Works:** tabs at any side of the page, with icons and tooltips; hovered, selected and disabled looks; tabs that don't fit go into more
  rows, the selected one's beside the page, or stay in one row with a button that lists the hidden ones; choosing with the mouse and with
  the arrow keys, Ctrl+Page Up and Ctrl+Page Down (within the row, round its ends, and from row to row); a click on the selected tab, or
  Ctrl+Up in the page, focuses the tabs, and Ctrl+Down goes to the page. A page that had the focus hands it to the next one's first
  component, or to the tabs where that page has none (`requestFocusForVisibleComponent`). A line between the tabs and the page, around
  the page, or none.
- **Checked:** the gallery's Tabbed panes page against the reference in Islands Light and Dark, 56 pictures in all: they differ only in
  glyph and pill edges, but for the names of scrolled tabs, which IntelliJ puts in the wrong place (`fork-candidates.md`). Rows for 80
  widths and the keys from each tab match the reference's too. The list of the hidden tabs, as it is on macOS and as on Windows and
  Linux, with and without icons and an entry under the mouse.

#### Tabs with actions

`jolt_ui::jb_tabs` (`JBTabsImpl`): tabs with buttons, toolbars and other components of their own. The editor's tabs share their labels,
layout, scrolling, dragging and list of hidden ones, but aren't one yet.

- **Works:** tabs at any side of the content, in one row that scrolls or in several; icons, badges, colors, tooltips, texts of several
  pieces, disabled, hidden and pinned ones. Buttons on a tab, always or with the pointer over it; a toolbar after the tabs, above the
  content or beside it; components before and after them. The button that lists the tabs out of view, whose rows have the tab's button. A
  tab is chosen as the button goes up over it; the middle button and Shift ask the owner to close it. Tabs are dragged to other places, or
  out of the row; Escape gives up. One dragged over them from elsewhere gets a place among them where it would go (`JbTabs::drop_over`); the
  rules for that are the editor's too. A title with an icon before the tabs. A pinned tab's label gets at most 2000 pixels long. With an
  option Tab goes to the selected tab, and the left and right arrow keys select others. A menu of the owner's with "Select Next Tab" and
  "Select Previous Tab", whose shortcuts work inside, also from tabs in tabs. The divider that makes a column of tabs narrower or wider.
  Marks that blink for an alert. The focus goes to what a tab prefers, or to what had it last.
- **Differs:** the arrow keys work on a tab with the focus, unlike in IntelliJ (see `docs/fork-candidates.md`), and its dotted frame is in
  the focus color in Islands Dark, where IntelliJ takes the system's. Over content without a scroll pane of its own the wheel scrolls the
  tabs in IntelliJ, as nothing else takes it.
- **Checked:** the gallery's Tabs with actions page against the reference in Islands Light and Dark, 94 pictures, hovered, dragged, dropping
  into others and with the list open: only glyph edges and single pixels differ. Where a tab dropped at 60 points goes. What each button and
  modifier does, the places of dragged tabs, and what is selected after a removed, hidden or disabled one. The editor's tabs before and
  after sharing the code: the same pixels in 13 states.
- **Not checked:** the tab menu's pixels, tooltips, and the divider's cursor on screen.

#### Breadcrumbs

`jolt_ui::breadcrumbs` (`Breadcrumbs`): the path of a settings page is one, and [the bar beside an editor](#breadcrumbs-of-the-editor).

- **Works:** icons, tooltips and bold texts; a font of any size, with which the gaps and icons grow; each crumb's own colors by whether it
  is hovered, chosen or inside the chosen one, with the arrows between different backgrounds; the editor scheme's colors for them
  (`PsiBreadcrumbs`) with their effects and font styles, of which the bundled schemes have none; lines that mark the chosen and the
  hovered crumb in place of the arrows (`Breadcrumbs::marker`, `editor.breadcrumbs.marker`), which nothing in Jolt uses yet; presses and
  context menus.
- **Differs:** two backgrounds of the same color always have an arrow between them. IntelliJ compares the color objects, so it may leave it out.
- **Checked:** the gallery's Breadcrumbs page against the reference in Islands Light and Dark, 30 pictures: only glyph edges differ. Which
  crumb is under the mouse, at the arrows' tips and notches, and with marker lines.

#### Main toolbar buttons

`jolt_ui::toolbar_combo` (`ToolbarCombo`): the main toolbar's wide buttons. The project, the branch and the selected file are ones.

- **Works:** icons at both ends, with or without a chevron; a color of its own; the hover color, which stays while the popup is open;
  a text that is cut to its room, down to four characters; disabled ones; the focus ring, Down, Space and Enter.
  Split ones (`ToolbarSplitButton`): the text and the chevron light up and are clicked separately, and Down opens the popup.
  HTML texts, which nothing in Jolt has yet.
- **Checked:** the gallery's Main toolbar buttons page against the reference in Islands Light and Dark, 136 pictures: only glyph edges
  differ. The app's toolbar before and after: the same pixels in six states; the button's empty border is now part of it under the
  mouse, as in IntelliJ.

#### Toolbars

`jolt_ui::action_toolbar` (`ActionToolbar`), horizontal or vertical, used by the tool windows, dialogs and popups.

- **Works:**
  - What doesn't fit hides behind an arrow, which shows the whole toolbar in a popup. The room for the arrow can be left out, and the
    least width can keep the first button.
  - Other layouts (`ToolbarLayout`): on one line that is cut off, and on several lines, with no more than about three. Either can give
    every item the size of the largest.
  - Buttons at the end, and one with the actions that aren't on the toolbar ("more"). Separators with a text. Insets of its own, other
    sizes and distances of buttons, and the small toolbar that goes into the middle of something else.
  - Split buttons, buttons with a text, check boxes of two or three states, and components of the view's own.
- **Missing:** its context menu with [Customize Toolbar…](#customize-toolbar), which only two toolbars of Jolt have. The layout that
  makes wide items narrower first is the main toolbar's own (`main_toolbar.rs`).
- **Differs:** where buttons at the end reach over others in a toolbar on one line, they are in front of them, not behind.
- **Checked:** the gallery's Toolbars page against the reference in Islands Light and Dark, 30 kinds: only the icons' edges and letters
  up to a device pixel off. The places also by tests. Seven views of the app at two sizes before and after: the same.

#### Floating toolbars

`jolt_ui::floating_toolbar` (`FloatingToolbar`, `AbstractFloatingToolbarComponent`): a toolbar that fades in over what it is on. Nothing
in Jolt has one yet.

- **Works:** fading in and out in times of its own, and back from half way; more or less of its background, or another color; hiding by
  itself after a while, unless the mouse is over it or close to it; several at the top right of a pane, which come as the mouse moves over
  that (`with_floating_toolbars`, `EditorFloatingToolbar`) and go at once by Escape, until the mouse has left where they were.
- **Missing:** the editor doesn't have them, as nothing in Jolt puts actions there yet (IntelliJ: reloading a changed build project, opening
  a page in a browser, reloading changed classes). Buttons in the color scheme's look, where that is dark in a light theme or the other
  way around (`EditorFloatingToolbarButtonLook`).
- **Checked:** the gallery's Floating toolbars page against the reference in Islands Light and Dark, 6 pictures each: only the icons' edges
  differ. When it comes and goes, and its place, by a test. **Not checked:** the fading by eye beside the reference.

#### The toolbar over selected text

`jolt_ui::hint_toolbar` (`FloatingToolbar`, a hint with a toolbar) and the editor's `selection_toolbar` (`CodeFloatingToolbar`).

- **Works:** it shows under text selected by dragging, and once the mouse moves over selected text; Show Context Actions, Extract,
  Surround, Comment and Reformat, without Extract in formats such as JSON, and More. The mouse opens a menu by resting on its button, Tab
  and Shift+Tab go to the next and the one before, a click on the button closes it. ⌥⏎ shows its list under the toolbar. It scrolls
  with the text and goes by Escape, typing, a press elsewhere, another window or a popup over it; the selection stays. "Don't Show
  Toolbar" turns it off, [Advanced Settings](#advanced-settings-page) on again. "Customize Toolbar…" opens
  [the dialog](#customize-toolbar) that says what is in it.
- **Missing:** the buttons for expressions while debugging.
- **Differs:** the mouse coming back to a button whose menu shows leaves that open. IntelliJ opens it anew.
- **Checked:** the toolbar with each of its menus and tooltips against the reference in Islands Light and Dark: only letter edges differ,
  and what can be done in the file. When it shows and goes, by tests and in the app. **Not checked:** its edges and shadow on screen, a real
  mouse, blocks selected in columns, Linux and Windows.

#### The toolbar over selected text in Markdown files

`markdown_toolbar` (`MarkdownFloatingToolbar`, a plain `FloatingToolbar`), and what its buttons do in `markdown_styling`.

- **Works:**
  - It shows over the line with the caret, also after a double click, but not for code. It stays while its buttons change the text, and
    they show what is on. It gets wider with its buttons, not narrower. Escape, a key that changes the selection and a press elsewhere
    hide it.
  - The heading menu opens by a click and stays open for another choice, as the option for toggles says.
  - Bold, Italic, Strikethrough and Code turn a format on and off: that of the selection, or without one a pair of signs around the
    caret. Create Link takes a copied address, or the path of a file that exists. The same button removes a link.
  - The list button opens a second toolbar with the three kinds. They make a list of the selected lines, change the list's kind, or make
    plain lines of it.
  - The five actions have their shortcuts in Markdown files. Where one is disabled, the next action with its keys has its turn: ⌘B in a
    link's text is Go to Declaration.
  - Undo names what it takes back. An advanced setting turns the toolbar off.
- **Missing:**
  - "Customize Toolbar…", which works for two other toolbars only. The editor's right toolbar with the layouts, and the live preview, which IntelliJ opens Markdown files in.
  - The code style's options for the signs of lists and of italic text: `*` for italic, and a list keeps its signs.
- **Differs:**
  - IntelliJ's formatter runs after a list is changed. It adds blank lines, moves tables, and may take a nested list apart. Jolt only moves
    the lines below an item with its text.
  - What a text consists of comes from `pulldown-cmark`. In unusual texts the two disagree, as for what follows a check box, a link in a
    link, or a heading underlined below several lines.
- **Checked:**
  - The toolbar in 13 states, the heading menu and the list buttons against the reference in Islands Light and Dark: only letter edges
    differ. Their places too.
  - The actions by IntelliJ's own tests, and against the reference in 1,121 random texts: 1,088 have the same text, carets and buttons.
    The others are the differences above.
- **Not checked:** its edges and shadow on screen, a real mouse, Linux and Windows.

#### Split buttons of toolbars

`ActionButton::split` (`SplitButtonAction`): an icon that acts, and an arrow after it that opens a menu. Nothing in Jolt has one yet.

- **Works:** both parts light up under the mouse with a line between them, and only the pressed one looks pressed; selected ones, whose
  icon part stays pressed; disabled ones, whose arrow keeps its color and does nothing; the menu under the arrow; tooltips; in toolbars
  and in the popup of one that is too narrow. What the icon does after a choice in the menu is up to the owner.
- **Differs:** with the focus, a key always does what the icon does. IntelliJ repeats the part that was pressed last.
- **Checked:** the gallery's Action buttons page against the reference in Islands Light and Dark, in 12 states: only the icons' edges
  differ. The parts' limits and the menu's place against the reference by a test.

#### Toolbar buttons with a text

`jolt_ui::action_button_with_text` (`ActionButtonWithText`), used by the scopes of Find in Files, Search Everywhere and Show Usages.

- **Works:** an icon before or after the text; an arrow for one that opens something; selected and disabled ones; the small font; one
  wider than its parts, with them at the left, in the middle or at the right; a text without the room for it cut with "..."; an
  underlined letter; its own margins, border, font size and color; the description or a whole help tooltip, with a shortcut if the
  owner gives one; in toolbars (`ActionToolbar::text_button`) and in the popup of one that is too narrow.
- **Checked:** the gallery's Action buttons page against the reference in Islands Light and Dark, 19 kinds, with the mouse over them and
  pressed: the sizes and places are the same, the letters are up to a device pixel off (the known difference in placing glyphs). The
  three popups that use it look the same as before.

#### Tags that can be removed

`jolt_ui::tag_button` (`TagButton`) for an option that is on, and `jolt_ui::tag_row` (`BeforeRunComponent`) for tags in an order, such as
the steps before a launch. For run configurations, which Jolt doesn't have yet; nothing uses them.

- **Works:**
  - A tag's cross, Delete and Backspace remove it, and the focus goes on to the next one. An icon, a tooltip, an error or warning
    outline, a double click.
  - A value after the name to choose from a list, which a click on it and Down open (`VariantTagButton`).
  - `tags_panel` for several, in as many rows as they need.
  - The row in an order numbers its tags, and has a button that adds one, with a link beside it while there are none. Tags are dragged
    to other places, shown by a line, and Escape ends the drag.
- **Differs:** the cross works at once. IntelliJ ignores a press within 150 ms of the mouse coming over it.
- **Checked:** the gallery's Tags page against the reference in Islands Light and Dark: 15 states and both places of the line. Only the
  letters are up to a device pixel off (the known difference in placing glyphs). Removing, keys and the places to drop by tests.
- **Not checked:** dragging with a real mouse, and the pointer meanwhile.

#### Progress bars

`jolt_ui::progress_bar` (`ProgressBar`): how far something is, or only that it goes on.

- **Works:** with a value and without one; passed, warning and failed ones in their colors; parts of several colors, by their counts;
  colors of its own; another thickness, flat ends; upright.
- **Missing:** a text in the bar, see [fork candidates](fork-candidates.md).
- **Checked:** the gallery's Progress page against the reference in Islands Light and Dark, 42 pictures: only the smoothing of the round
  ends differs.

#### Loading overlays

`jolt_ui::loading_decorator` (`LoadingDecorator`, `JBLoadingPanel`): a spinner over what is being loaded. The preview of the context
actions has the small one in its corner, the changes in the Push dialog the big one.

- **Works:** the big spinner with a text under it, or none; over what was there, or hiding it; in places too small for it; the small one
  in the corner over a pale editor background; the wait before it shows; fading out, with the spinner at rest; graying what was there
  (`LoadingDecorator::grays`, `startLoading(true)`), which nothing in Jolt or the platform asks for. Instead of a spinner, a strip of
  light along the top, or a thin progress bar along the top or the bottom, with or without a value (`ProgressBarLoadingDecorator`,
  `BuildProgressStripe`); nothing in Jolt has that one yet.
- **Missing:** the places where IntelliJ shows the big one and Jolt nothing yet: the log's changes and commit details. Comparing
  branches isn't ported.
- **Differs:** what is grayed is what is there, not a picture taken at the start, so changes under it show. IntelliJ's picture shows only
  on screens without scaling, and not the first time: `LoadingLayer` compares its size in pixels with its own, and otherwise hides
  all behind the panel's background.
- **Checked:** the gallery's Loading overlay page against the reference in Islands Light and Dark, 28 pictures: only glyph edges differ,
  and those of the grayed text, for which the reference was given a picture. The wait and the fade by their frames.
- **Not checked:** the preview's own, in the app, with a language server that takes that long.

#### Dialogs with steps

`jolt_ui::wizard` (`Wizard`, `AbstractWizard`): a dialog with the buttons Previous and Next, and Create on the last step. Nothing in Jolt
has one yet.

- **Works:** the steps slide in from the side they are on; a step can say what has the focus, run something before it shows, keep Next
  disabled, and refuse to be left with an error; steps in another order or left out; one step alone, with OK; Enter for the next step;
  the help button and F1; the buttons' places and sizes on macOS, and on Windows and Linux.
- **Missing:** a picture beside the steps (`Step.getIcon`), which no step in the platform has.
- **Checked:** the gallery's Dialogs with steps page against the reference in Islands Light and Dark, 4 pictures each: only letters up to a
  device pixel off. The places on Windows and Linux against the same layout built in the reference on macOS. The order, the errors' way
  and the keys by a test. **Not checked:** on real Windows and Linux.

#### Loading skeleton

`jolt_ui::editor_skeleton` (`EditorSkeleton`, `EditorSkeletonNew`): blocks in place of an editor that takes long to load. Nothing in Jolt
uses it yet.

- **Works:** the blocks of the line numbers, the gutter's icons and the text, cut off where there is no room; fading in from the
  background, then pulsing, or standing still with animations turned off to save power; its colors from the color scheme's background, or
  another one; going on from where a skeleton is that it replaces.
- **Missing:** when an editor shows it (`EditorSkeletonPolicy`), and the saved layout's skeletons as a window opens
  (`EditorsSplittersStartupSkeleton`). Jolt has no editor yet that waits for its text.
- **Checked:** the gallery's Loading skeleton page against the reference in Islands Light and Dark, two sizes: up to 3 of 255 levels off,
  at the corners. The colors as time passes against the reference's by a test.

#### Badges

`jolt_ui::badge` (`Badge`): a word in a pill. The code completion settings have a "Beta" one.

- **Works:** "New", "Alpha", "Beta", "Trial" and "Free" in their own colors; a word of its own in any of the six colors; disabled.
- **Works:** a badge instead of an icon in tabs (`Tab::icon`), and as the second icon of actions in list popups, after the text or at
  the row's end, in menus (`second_icon`), and in the rows of lists (`lcr_row.rs`). Nothing in Jolt has one there yet; the gallery
  shows them.
- **Checked:** the gallery's Icons page against the reference in Islands Light and Dark, 24 pictures: only glyph edges differ. The settings
  page before and after: the pill is a pixel narrower, as in the reference.

#### Check boxes with a third state

`CheckBox::three_state` in `jolt-ui` (`ThreeStateCheckBox`), for something of which a part is on. Check box trees show the same icon.

- **Works:** the three looks, focused and disabled too; a click or Space from checked to clear, to the third state, and back to checked;
  one whose third state the user can leave but not reach (`setThirdStateEnabled(false)`).
- **Checked:** the gallery's page against the reference in Islands Light and Dark, 24 pictures: only glyph edges differ.

#### On/off switches

`jolt_ui::on_off_button` (`OnOffButton`). Search Everywhere shows them in the rows of toggles, where they only show a state.

- **Works:** a click or Space turns it; Tab reaches it, a press focuses it; disabled. It looks the same under the mouse and pressed.
- **Checked:** the gallery's page against the reference in Islands Light and Dark, 16 pictures: none differs. Search Everywhere
  before and after: no difference.

#### Segmented buttons

`jolt_ui::segmented_button` (`SegmentedButtonComponent`, and `SegmentedChoice` for the UI DSL's `Row.segmentedButton`). The diff viewer
chooses its viewer with one.

- **Works:** segments with an icon, a text or both, and their tooltips; one of them disabled, or all; none selected; hovered, pressed and
  focused; Left and Right select, or the keys that the keymap has for them; an error's or a warning's outline; one as wide as its place,
  whose segments share the extra room; more choices than fit (six by default) as a combo box, whose list has
  the disabled ones gray and passes over them.
- **Checked:** the gallery's page against the reference in Islands Light and Dark, 62 pictures: only glyph edges differ; so do the combo
  box and its rows with icons, a disabled one among them. The clipboard's comparison before and after: no difference but for a pressed
  segment, which now shows it.

#### Lists

`jb_list.rs` in `jolt-ui` (`JBList`), used by several dialogs, such as Unstash, Files Read-Only and Paste from History.

- **Works:**
  - The arrows, the page keys, Home and End; where several rows can be selected ⇧ extends the selection, and ⌘A selects all
    (Ctrl+A on Windows and Linux), or those that a speed search finds. Where one row can be selected the keys with ⇧ move it.
  - The keymap's shortcuts for the caret (`ListActions`), as ⌃N and ⌃P on macOS, and ⌥↑ and ⌥↓ to the first and last row.
  - Rows as high as what is in each (`JbList::set_row_heights`), for which nothing in Jolt has a use yet.
  - A key that goes to a row that doesn't show whole puts a whole row at the top of the view (`BasicListUI`), unless the list has the
    keymap's shortcuts, which scroll by `ScrollingUtil`'s rules.
  - Tab goes to a list and on to what follows it.
  - ⌘C (Ctrl+C, also Ctrl+Insert) copies the texts of the selected rows, a line each. Trees, tables (tabs between the cells) and
    combo boxes that aren't editable have it too (`copied_rows.rs`). A view with a Copy of its own keeps that. The settings' pages, the
    Keymap page's actions and the commit inspections copy their paths, the branches popup a branch's whole name.
  - In a list without a speed search typing goes to the next row that starts with it (`type_ahead.rs`).
  - A row dragged onto another one changes places with it (`JbList::set_row_dragging`, `RowsDnDSupport`), as in tables. Or it goes into
    others, above or below them, as their owner allows (`RowDrops`, `RefinedDropSupport`), as in tables and trees. No list in Jolt has
    rows to put in order yet, and nothing drops rows into others.
  - F2 edits a tree's node in place (`Tree::set_editable`, `Tree-startEditing`): a field over its icon and text, the name selected in
    it. Enter keeps what was typed; Escape, a press elsewhere in the tree, another selection and a node that expands or collapses don't.
    Nothing in Jolt has names to edit in a tree yet.
  - A tree's selection reaches past the end of a long row, or keeps its distance from the edge (`Tree::shrinks_long_selection`).
  - Tooltips of a list's rows (`JbList::set_tooltips`), a menu for a right click (`set_popup_menu`), which selects nothing, and the icon
    that turns in the corner of a list or table while its rows are worked out (`set_busy`).
  - While the hint of a cut-off row shows, the row is laid out at its full width, so that what is at its end is only in the hint.
  - Any component can edit a node instead (`Tree::set_editor`). Where rows have heights of their own, the row gets the component's.
- **Checked:** the keys that lists, tables, trees and combo boxes take, against a list of all input maps in the reference (the
  gallery prints Jolt's with `--inputs`); what is copied, in unit tests; the line of a dragged row in both Islands themes, its place at each
  row, and that such a press selects no others; rows dropped into and between others in a list, a table and a tree, in both themes;
  names edited in a tree, short, long and done, in both themes, and what ends the editing; a node edited with a combo box, in rows of one
  height and of their own.
- **Differs:** ⌘C on a stash copies its text; IntelliJ copies the label's HTML. With several commit inspections selected all are copied;
  IntelliJ copies the last one that was selected.

#### Lists side by side

`jolt_ui::finder_panel` (`FinderPanel`, `FinderRecursivePanel`): each list shows what is in the item chosen in the one before. Nothing in
Jolt uses it yet; in IntelliJ plugins do.

- **Works:**
  - Items with an icon, a tooltip and a color of their own, and an arrow at those with more in them. At the right of a list is another one,
    any component, or "Nothing selected".
  - Left and Right go between the lists; the first item is chosen in one that has none. Enter and a double click open the item.
  - Typing filters a list. ⌘C (Ctrl+C) copies the item's text.
  - A right click shows Previous, Next, Edit and what the owner adds (`FinderSource::actions`).
  - Rows of another height than the usual one, all of them or each its own (`FinderSource::item_height`).
  - The items may take a while: meanwhile an icon turns in the list's corner. When they are asked for anew (`update`) what is chosen
    stays so, in the lists after it too; for an item that is gone the one in its place is chosen.
  - A list is 200 wide at first, then a part of the width; the dividers' places can be remembered (`Proportions`).
- **Checked** against the reference in Islands Light and Dark: nothing chosen, a folder and a file, in the first and the second list, with
  and without the focus, an empty folder and a name too long for its list, 16 pictures: no difference; nor in 6 with higher rows. That row and its hint under the
  mouse, the menu, what a right click selects, tooltips, where the turning icon is. The keys and updates in unit tests.

#### List rows made of cells

`jolt_ui::lcr_row` (`LcrRow`, the UI DSL's `listCellRenderer`). Search Everywhere's files, symbols and actions and the popup of a name's
implementations have them.

- **Works:** icons, badges, texts and switches in any order, 6 apart or without a gap; each text's font, style and color, the gray that
  stays gray in a selected row, and what a search found in it; a wave under it, in the text's color in a selected row; texts of different fonts on one line; one or more cells that take the
  room that is left, with what they show at the left, in the middle or at the right of it; rows as high as other lists' or as their
  cells need; a background and a selection color of its own; a disabled list's gray; too little room, where the aligned cells give way and the last ones lie over those before them.
- **Differs:** a separator above a row, its tooltip and the text that is copied belong to the list (`ListItem`, `JbList::with_text`),
  not to the row.
- **Differs:** combo boxes and list popups draw their rows on their own.
- **Checked:** the gallery's List page against the reference in Islands Light and Dark, 20 pictures: only glyph edges differ. Search
  Everywhere and the implementations' popup before and after, 12 pictures: no difference.

#### Lists of elements to mark

`elements_chooser.rs` in `jolt-ui`; used by Search Everywhere's filter, whose popup never has the focus.

- **Works:**
  - A click on a check box marks its element.
  - Space marks the selected elements, or unmarks them if they all are marked.
  - The arrows, the page keys, Home and End; with ⇧ they select several, as ⌘A selects all (Ctrl+A on Windows and Linux).
  - Typing leaves only the elements that match, with the matches highlighted, until Escape. The filter stays while the focus is
    elsewhere.
  - The list disabled, with its boxes and texts grey. Nothing in Jolt needs it yet.
  - An element's location, text color and background (`ElementProperties`), for which Jolt has no use yet either.
- **Differs:** typing always selects the first element found. In IntelliJ it's another one if a mark was changed before by code while
  nothing was selected (the selection isn't carried over to the filtered rows).
- **Checked** against the reference in both Islands themes: usual, disabled and typed in, also with locations and colors, and those hovered
  and selected; what is selected after typing, Backspace and Escape; the rows and marks after the arrows, the page keys, Home and End,
  with and without ⇧, Space and Enter.

#### Text fields

- **Works:**
  - Keys go to the keymap's text-component editor actions first (word moves and deletes, line
    ends, Delete Line, Cut Line End, Extend Selection, Toggle Case, line Copy and Cut, Emacs' cuts and copies), then to the look
    and feel's input map (Aqua's on macOS, Basic's elsewhere).
  - Words end where the editor's settings say: at "CamelHumps", at a word's start or end, and at line breaks. Those of the input map,
    ⌃W in a field for one, go as far as their line, and leave selected what else was.
  - In text areas on macOS ⌃N and ⌃P go to the line below and above, ⌥⇧↓ and ⌥⇧↑ select to the ends of the paragraph.
  - Undo and redo one change at a time, as Swing's `UndoManager`. A text that Jolt sets itself starts undo anew, but in a text area,
    where undo takes it back.
  - A press beside the text, on the field's padding, places the caret. The selection goes on while the mouse is dragged out of the
    field, scrolls it there, and goes on by characters after a double or triple click.
  - Escape empties a search field with a text first; the next one goes to the dialog or view.
  - Double click selects a word by the JDK's word iterator, which takes runs of ideographs, hiragana and katakana apart; triple
    click selects the line.
  - Caret blink, scrolling to the caret, composed text underlined, pointer hidden while typing.
  - Fields with a border scroll in whole pixels and keep the width of their left margin in view after the caret. Only a moved caret
    or a new text scrolls them: a field that gets narrower shows its text from the same place. (In the reference it is scrolled by
    a pixel then, if the text fitted before.) A read-only field's caret is fainter and doesn't blink. The empty text of a form's field hides while the field has the focus.
  - Owners that handle keys (popup lists, Search Everywhere, speed search, find bar) claim them
    first.
  - On Linux a middle click pastes what was selected last in any program (`Toolkit.getSystemSelection`), and what is selected in a
    field can be pasted that way elsewhere. By a test only.
  - Search fields show the hand over their clickable icons.
  - Search history (`search_history.rs`, `SearchTextField`): the last five searches. A press on the icon, ⌥↓ or Show Search History
    lists them, ⌥↑ goes back through them; one is remembered as the field loses the focus or its list opens. Kept between runs for
    the settings' search, the Keymap page's filter and the log's text filter.
  - Fields for a path have a browse button (`browse_field.rs`, `TextFieldWithBrowseButton`): a click, Tab and Space, or Shift+Enter
    in the field opens the system's chooser in the folder of the field's path, or in the closest one above it, and the path chosen
    goes into the field. On the Git page and System Settings.
    The path is completed (`path_completion.rs`): ⌃Space, and typing after that, lists the folders, and the files where one can be
    chosen, that go on with it. `~` is the user's home. Without path variables (`$HOME$`).
- **Checked:** 47 keys and double clicks on 29 texts, text, caret and selection after each. The word moves and deletes, Extend
  Selection and Toggle Case at each place of two texts, with a selection and without, with "CamelHumps" on and off: 3692 cases as in
  the reference. How far a color field's digits scroll, for each place of the caret. 32 editor actions, those that delete, cut, join
  and select lines and the kill ring's among them, at each caret and selection of three texts, one of them read-only: 14 000 cases
  as in the reference but for these. The caret and deletion keys of macOS with each modifier, 83 of them, at each caret and selection of
  three texts: 36 000 cases as in the reference. 14 caret keys of texts that can only be selected: 2 700 cases.
- **Differs:** Cut up to Line End at the text's end leaves the clipboard alone, which IntelliJ empties. Cut Region only copies from a
  read-only text, which IntelliJ changes.
- **Checked** too: a field with a history and its list against the reference in Islands Light and Dark: 12 pictures without differences; the order of
  ⌥↑, what is remembered, the list's place. Not checked: the list on screen.
  The completion of a path to a file on the Git page, light: the same entries, order, size and selection as in the reference, for a
  folder with hidden, ignored and linked files. Not checked: Windows' hidden files.
- **Works:** text dragged from an editor or from another program can be dropped in a field (`text_drag.rs`), where the caret shows the
  place. It goes there selected, with the focus, and away from the editor unless it is copied (⌘, Ctrl elsewhere). Checked against five
  steps of each kind of field in the reference, and in the app with the find bar; from other programs by tests.

#### Combo boxes

- **Works** (`combo_box.rs`):
  - Every box opens its list as a window of its own, of the kind IntelliJ gives that box: the plain one
    (`DarculaComboBoxUI.CustomComboPopup`) or the one with speed search (`DarculaJBPopupComboPopup`).
  - Closed: ↓, Space, ⌥↓ and ⌥↑ open it; Home, End, Page Up, Page Down and typed letters choose at once; ↑ does nothing.
  - Open, the plain one: the arrows choose at once, Enter takes the row under the pointer, dragging from the box into the
    list and letting go chooses, the wheel outside closes it.
  - Open, the other one: the arrows only move, Enter and a click choose, typing filters.
  - Sizes and places from the renderers' and the theme's insets, in both densities.
  - A list has the background of its box, the plain one's too (checked for eleven kinds in the reference, and in Merge, Pull and Rebase).
  - Editable boxes: what is typed is taken when the field loses the focus, at once for file masks. A press on the arrow
    keeps the text typed and opens a list without items too; the keys put the chosen item back first.
  - An editable box is one Tab stop, a disabled one none. Enter takes what is typed and presses the dialog's default button. A press
    beside its text gives it the focus and opens the list.
  - The plain list is as wide as its box asks for; a longer item is cut off with "...".
  - Items with something at their right ends (`LeftRightRenderer`: Quick Definition's places); without room for both an item covers
    its end.
  - [Completion while typing](#editors-in-combo-boxes) in the branch fields of Merge, Pull and Rebase.
  - Speed search in the closed box (`set_speed_search`): the text shows over it, arrows, Home and End go to the other matches, Space
    doesn't open the list. Only the gallery has one: IntelliJ's are Git's repository fields for several repositories.
  - Items that can be edited (`ComboBox::with_editable_items`, `ComboBoxWithEditableItem`), only in the gallery: choosing one makes the box
    editable, with the item's text or an empty one for a value of one's own; another item makes it a plain box again.
  - A text with a combo box's arrow and nothing around it (`combo_box_label.rs`, `JBComboBoxLabel`), for cells that open a list.
- **Checked** against the reference, place, size and pixels of the lists:
  - Dark and light: Appearance, Editor General, Code Folding, Font, Live Templates, Postfix Completion, Reset Head.
  - Dark: Stash, Pull, Rebase, Find in Files, Search Everywhere's file mask, Rename.
  - Compact: Font, Live Templates, Postfix Completion, Reset Head, Rebase.
  - The closed box's speed search: 24 keys, and its look in dark and light.
  - Dark and light: items to edit, each kind chosen, and their list; the focus goes to the text of the chosen one; the label with an arrow, enabled, disabled and cut off.
  - Dark and light: the closed box with text at the items' ends, with and without the focus, and too narrow for both.
- **Differs:** typed letters look for the text shown; IntelliJ for the value's own name (`toString`), which may be another.
- **Not checked:** Tag's, Unstash's and
  Push's lists; boxes in table cells; path fields with a history; the edges on screen; a long
  list scrolled by dragging; Linux and Windows.

#### Editors in combo boxes

`box_editor.rs` in `jolt-editor`: the branch fields of Merge, Pull and Rebase (`ComboBoxWithAutoCompletion`) and the name in the
Rename dialog (`EditorComboBoxEditor`) are editors of one line, with the editor's keys, undo, selection and caret.

- **Works:**
  - Typing in a branch field lists the branches that contain the text, any case: those that start with it first, then those
    chosen before. ⌃Space asks again, and does nothing in an empty field.
  - The first row is grey until an arrow key makes it the chosen one. Enter inserts, Tab replaces the rest of the name, Escape
    closes only the list; `.`, `,`, `;`, `=`, `(` and Space insert too.
  - Undo and redo; what is left after either is looked for too.
  - In Rename's name ⌃Space offers the old name, matched as code is; it takes the place of the whole text.
  - Rebase's `--root` leaves the upstream field without its editor: the branch shows gray, any other text not at all.
  - The list's menu, tips and settings are the editor's.
- **Checked** against the reference: Merge (dark and light), Pull, Rebase (with `--onto` and `--root`) and Rename (dark and
  light): texts typed step by step, undone and chosen, the list's place, size and pixels, its menu; the selection and the caret.
  A name longer than the field: how far it scrolls at each of its 84 places of the caret, and the fields without the focus in Merge, Pull
  and Rebase. What a blank lists, alone and after 12 texts.
- **Not checked:** the list's edges on screen; Linux and Windows.

#### Validation tooltips

`validation_popup.rs`: `ComponentValidator`, one component for every dialog, number field and the New File popup.

- **Works:**
  - Shown over a wrong field when it has the focus or the pointer comes over it; hidden by a press elsewhere, by Escape (before
    the list and the dialog) and when the pointer leaves. It moves with the dialog.
  - Links in the message (`ValidationTooltip::on_link`); none of Jolt's messages has one yet. Such a tooltip stays for 150 ms after the
    pointer or the focus has left the field, and as long as the pointer is over it.
  - The message is HTML. Wider than 384, it wraps at that width.
  - Pressing the default button marks every wrong field and gives the first one the focus.
  - A press on a dialog's empty room leaves the focus where it was.
  - A long word is cut off with "..." where the text wraps.
- **Checked** against the reference: Rebase and Pull, their fields and the tooltip, light and dark; messages with links, also under the
  mouse and over several lines, and when they close. In Jolt only: New Branch, Define
  Remote, a number field in the settings.

#### Action links

`LinkLabel::action`, `DropDownLink`: `ActionLink`, a button that looks like a link.

- **Works:** a Tab stop with a focus ring; Space presses it, ↓ too where it opens a list; a press doesn't take the focus. The
  context menu of a link to the web opens the page or copies its address (`BrowserLink`).
- **Checked** against the reference: "Modify options", plain and focused, both densities.
- **Not Tab stops:** links in notifications and banners (`LinkLabel`, which takes the focus only with a screen reader), and those of
  the search bar and Search Everywhere, whose Tab has its own order.

#### A part that folds away

`jolt_ui::folding_splitter` (`FoldingSplitter`, `SplitterWithSecondHideable`): two parts one over the other with a titled line between
them, as over the diff in IntelliJ's commit dialog. Nothing in Jolt uses it yet.

- **Works:** a click on the title shows or hides the lower part, and tells the owner by how much to make the window higher or lower, so
  that the upper part keeps its height. While both show, the line can be dragged; a double click makes halves. The share to remember.
- **Missing:** parts beside each other, which IntelliJ allows but doesn't use.
- **Checked** against the reference in Islands Light and Dark: folded and open, no difference; the heights as it opens, is dragged beyond
  both ends, gets higher, folds and opens again, in unit tests.

#### Details pages, and lists with a page for each item

In `jolt-ui`; nothing in Jolt uses them yet.

- **Works:**
  - `details_component` (`DetailsComponent`, `Banner`): a page with a banner that says in bold where it is and has links at the right, or
    a text in the middle while there is no page.
  - `master_details` (`MasterDetailsComponent`): a tree of named items, with groups, and the page of the selected one beside it. Its
    actions are in the toolbar over the tree, in the tree's menu and on keys; an action can offer a list to choose from, with
    its name as the title and one entry selected at first; with a single entry there is no list and that one is taken. Selecting an
    item from code opens the groups it is in, and a group itself. A page is made when it first shows, and shows 100 ms after a key selected its item, or at once on a click. Several selected items can have a page
    together, or else the first one's shows. After a deletion the next item is
    selected. Items are added by the order of their names. The check for empty and double names, and the names of an item and its groups
    to find it again. The divider stops at the width that the page needs (`least_width`) and at 100 for the list.
  - `named_page` (`NamedConfigurable`): the item's name over its settings. An empty name gets a wavy line under the label with a tooltip,
    and isn't taken.
  - `named_items` (`NamedItemsListEditor`): such a list with Add, Delete and Copy, which ask for a name that no other item has; whether
    the items changed, to apply them or go back.
  - The dialog that asks for a text can have the question mark at its left (`InputDialogOptions::question`).
  - The buttons after the usual ones over a list can have a shortcut, which their tooltip shows, and a popup (`ExtraAction`).
- **Missing:** the project's icon in the banner (`forProject`), which nothing in IntelliJ sets, and going back and forward between the
  items (`History`), which needs the Settings dialog's own Back and Forward.
- **Checked** against the reference in Islands Light and Dark: the banner with a path, with links and with no page; the list with an item
  that can be renamed and one that can't, the focused name field, an empty name, no items, icons, several selected with
  a page together, groups, the tree's menu with and without a submenu, the popup of an action that offers a list: no difference. The
  dialog's icon has only different edges. The menu's entries and which are enabled, the tooltips of the buttons, and where the divider
  stops: 100 at the left, and at the right 220 with a name, 41 with a short text. Adding, renaming, copying, deleting, groups, names
  and paths in unit tests.
- **Differs:** the settings below the name count for that width only where the owner gives their least width
  (`NamedPage::with_least_settings_width`), as an element here can't be asked for it before it is laid out.

#### Labels with a state

In `jolt-ui`. Jolt shows only the last one yet, in the header of a comparison.

- **Works:** a label with a wavy line and a tooltip for what is wrong with it (`error_label`); a line that says how something went, with
  a turning icon until then (`status_panel`); colored text with a turning icon at its end (`text_with_progress`); a blue label that is
  underlined under the mouse (`LinkLabel::blue`); what a comparison found, with an icon and a color where it has them, after a turning
  icon while it is at work (`diff_status`). In a comparison it turns after 300 ms, or at once in a window without the focus.
- **Differs:** a long status is cut off, where IntelliJ breaks it into lines that its place may have no room for.
- **Checked:** against the reference, each in Islands Light and Dark: with and without an icon, in the middle, in progress, failed, done;
  a comparison's status in four states. A comparison of two large files in Jolt, which shows the icon until it is done.

#### Popups for the name of a new item

`input_popup.rs` in `jolt-ui` (`NewItemSimplePopupPanel` and the panels that extend it). Jolt asks for the names of files and folders with
it; the two kinds with a list are only in the gallery.

- **Works:**
  - Enter checks the name and takes it, or says why not over the field. Escape and a press outside cancel.
  - A list of the kinds that the item can be of (`with_kinds`). Up and Down choose one, from an end on at the other, while the field keeps
    the focus. The field has the kind's icon, and its usual name unless the user has typed another. A double click takes the name. A
    single kind has no list. The name can choose the kind until the user does (`with_kinds_by_name`).
  - A list of names to take (`with_suggestions`), under where they are from. Typing finds them, and the popup gets as high as those that
    are left. Shift+Up and Shift+Down choose several, all of which are taken.
  - For both, a `JbList` can follow a field, have names above its groups of rows, and other room around them than the theme's.
- **Missing:** who suggests folders (`CreateDirectoryCompletionContributor`), as languages do that in IntelliJ, and templates of files.
- **Differs:** where a name chooses the kind, IntelliJ looks at the old name with the letter typed at its end, and at nothing for a name
  that is pasted. Jolt looks at the name as it is then.
- **Checked** against the reference in Islands Light and Dark: 13 pictures each and what each key chooses and writes, all the same but for the
  caret, which blinks. The popup's top stays where it is on screen as the list gets shorter.

#### Parts of plugin pages

What a page of plugins needs beside its texts, for now only in the gallery. The page itself isn't there yet.

- **Works:**
  - "Install" outlined, filled or plain, "Update", and what an installed one says (`plugin_button.rs`), all as wide in a list.
  - "Install" with other ways to do it behind its arrow, whose list is closer to the button, has no lines and starts with nothing chosen
    (`OptionList`).
  - Tags (`tag.rs`), links that get fainter under the mouse, as large as a text, tiny, or as a badge; ratings in stars (`rating.rs`);
    numbers in a pill (`count.rs`).
- **Checked** against the reference in Islands Light and Dark: 55 pictures each, with the focus, hovered and pressed, and the list.
  Not checked: the list's place on screen, only by a test.

#### Rating something

`rating_field.rs`: five large stars to give (`RatingComponent`); `rating_block.rs`: the part of a feedback dialog around them
(`RatingBlock`). For now only in the gallery.

- **Works:** a click gives as many stars as it is on, and takes them back where they are given already; the stars light up under the
  mouse; the arrows, Tab, Shift Tab and the digits 1 to 5 go from star to star, Enter gives them, and Tab leaves it from the last star.
- In a dialog: what is rated, a hint under it, and the stars. Where a rating is required, the dialog's button gives them the focus and
  shows what is missing over them until there is one.
- **Missing:** several ratings under one title (`RatingGroupBlock`).
- **Checked** against the reference in Islands Light and Dark: none, three and five stars, each plain, hovered and with the focus, at most
  5 levels off; the part of the dialog with and without a hint: only letter edges differ; how far over the stars the error is. The keys
  and when the error shows by tests.

#### Presses

`press.rs`: which presses count on buttons and links.

- **Works:**
  - Only the left button presses a button, and focuses one that takes the focus.
  - An action button looks pressed only while the mouse is over it, and no other one lights up until the button is released. ⌘-click
    does nothing.
  - A plain link and a hyperlink label let a press go once the mouse leaves; an action link and a button don't.
  - Small buttons for closing and pinning ignore a click with Shift.
  - An option button's arrow opens its list on press. Clicks leave the focus where it is. In a dialog ⌥⇧⏎ opens the next one's
    list, and the tooltip says so.
- **Checked:** tests, and the source of each rule; the pictures at rest against the reference.
- **Differs:** a right or middle press on a list, a tree or a table takes the focus. IntelliJ's only selects there.

#### Clicks on rows

`list_selection.rs`, `tree.rs`, `checkbox_tree.rs`: what the mouse selects in lists, tables and trees.

- **Works:**
  - ⌘-click (Ctrl elsewhere) adds or removes a row, also the only one of a single selection; ⇧ selects from the anchor, ⌘⇧ adds to
    the others. The arrow keys go on from a row just removed.
  - A double click counts when the button is let go, within 4 pixels of the press.
  - A middle press selects a tree's row.
  - A click on a check box in a tree selects only its row, and a double click there opens nothing. Boxes can be disabled one by one,
    and a tree can check by a click anywhere on a row.
- **Checked** against the reference: 57 clicks and keys in trees, lists and tables, the selection, lead and anchor after each; 6 on
  check boxes; the check box trees' pixels, dark and light.
- **Works:** lists of check boxes (`check_box_list.rs`), with second texts at the right and boxes disabled one by one. A click on a box
  changes it, and Space all the selected ones. Checked against the reference: 30 clicks and keys, 12 pictures in both Islands themes.
  Nothing in Jolt has one yet; the gallery shows them.

#### The mouse in menus

`popup_menu/mouse.rs`, `menu_bar.rs`: context menus and the menu bar.

- **Works:**
  - Press, drag to an item and let go, also from a name in the menu bar. With the right button, at least 10 pixels and 100 ms, on
    macOS and Linux. A submenu opens at once under the dragged mouse.
  - On the way to a submenu the mouse may cross other items; they are taken once it goes elsewhere for 50 ms.
  - A submenu that is left is gone at once, without fading, as in the reference (filmed on Windows).
  - Any button chooses on macOS and Linux, the left one on Windows. A click on a disabled item closes the menu.
  - A press outside closes the menu and counts there too, so a right click elsewhere opens the menu there. The wheel closes it too.
  - On Windows a context menu opens when the button is let go.
  - A tool window's options button closes its own menu. No hover popup shows in an editor while a menu is open.
  - Nothing beside an open menu is hovered: no colors, buttons, tooltips or cursors, in any window (`hover_rest.rs`). The same goes for the
    window under a popup that a press beside it closes. The names of a menu bar go on, as the mouse over one opens its menu. This differs
    from IntelliJ on purpose, whose components go on with their hover effects. Views have nothing to do for it, unless they listen to
    `MouseMoveEvent` and go by the place alone: they have to ask `Hitbox::is_hovered`.
- **Checked** against the reference: about 60 presses, moves and releases, as tests.
- **Not checked:** with a real mouse; on Windows and Linux.

#### Menus that wait for Git

`popup_menu/filling.rs` (`ContextMenu::fill`): the menus of files, editors, tabs, the navigation bar, bookmarks and changes, and the
Copy popup. What they show depends on what git has of the file.

- **Works:**
  - The window goes on while git is asked.
  - After 300 ms the large progress icon shows where the menu will be.
  - A key, a press of the mouse, another menu and leaving the window give the menu up.
- **Missing:** IntelliJ shows no progress icon on an icon in the gutter.
- **Checked:** nine menus have the same pixels as before they waited, and open as quickly. The icon and giving up with answers that take
  two seconds. Not against the reference.

#### Context menus from the keyboard

Show Context Menu (`ShowPopupMenuAction`, `SHOW_CONTEXT_MENU`): the context menu key on Windows and Linux, on macOS from Find Action or with
a shortcut of the user's own.

- **Works:** in trees, lists, tables, the log, the list of projects, the navigation bar and the editor, the menu opens where a popup about
  the selection goes: under the caret, at the selected row closest to the middle of the view (a tree scrolls to it), or in the middle
  without a selection. The documentation's opens in its middle.
- **Missing:** the menus of what has the focus but no selection, such as a tool window's button.
- **Checked** against the reference: the places in the editor, the Project view and a list; the log's by its rule. The reference didn't open
  its menu, as it had no focus in the background.
- **Not checked:** the key itself on Windows and Linux.

#### The mouse and keys in list popups

`list_popup/mouse.rs`, `list_popup.rs`, `lookup_popup.rs`: popups of actions, choosers, the navigation bar's lists and completion.

- **Works:**
  - The mouse selects the row it moves over, and none over a disabled one. It chooses the selected row when the left button is let go,
    also after a drag. A popup that comes up under a still mouse selects nothing.
  - Choosers select the row pressed, and choose nothing with ⇧, ⌃ or ⌘ held. The navigation bar's lists choose at the press, on Windows
    when it is let go.
  - On the way to an open next step the mouse may cross other rows. In the next step it selects the row that this belongs to.
  - A title moves its popup, and a middle or ⇧-click on it closes the popup. A chooser's title does so where IntelliJ makes it movable.
  - ⇧Escape closes the popup with those it came from. Enter chooses only without modifiers.
  - The search takes pasted text, letters typed with ⌥ on macOS, and the shortcut for deleting to a word's start.
  - An item's own shortcut chooses it, and the editor's shortcuts for moving the caret move the selection.
  - A row that can be chosen and also has a next step shows a "⋮" button for the step while it is selected (`ListItem::with_step`).
    The button, Right, or resting on the row in a popup that opens its steps on hover shows the step. No popup of Jolt has such a row yet.
  - A disabled row with a next step has no arrow.
  - A popup that stays open for toggles keeps its rows and its width: an entry that went is disabled, one that came shows the next time.
  - Completion: the pressed or dragged row is selected; a double click inserts it when the button is let go.
- **Checked** against the reference: about 80 moves, clicks, drags and keys in a list popup, as tests.
- **Not checked:** with a real mouse; on Windows and Linux.

#### Keyboard focus

- **Works:**
  - Text fields, combo boxes, tables, trees, buttons, option buttons and check boxes take focus.
  - Tab and Shift+Tab follow layout order, or the one a component lists (`focus_order.rs`, `ListFocusTraversalPolicy`).
  - Darcula focus rings; Space presses buttons and toggles check boxes; Enter is the default
    button's.
  - Dialogs focus their preferred component, else the default button.
  - Tab reaches the chosen one of several radio buttons, or the first enabled one where none is chosen yet or that one is
    disabled, from either side; the arrow keys choose the next or previous enabled one, going round.
  - The controls IntelliJ keeps the focus from don't take it: the buttons beside a field, the calendar's button, the check boxes over the
    lists of Search Everywhere and the Switcher, the buttons of Search Everywhere's filter, the viewers of a comparison.
- **Checked:** the Checkout alert and the New Branch dialog.
- **Missing:**
  - A press on a toolbar button that takes no focus, in a window that isn't active, focuses the main component of the tool window or
    editor around it in IntelliJ (`requestFocusInNonFocusedWindow`). On a focusable button it focuses that, as in Jolt; on Windows
    and X11 only if the system tells of the press before the window is active.

#### Help tooltips

- **Works:** a port of `HelpTooltip`:
  - Delays: 500 ms (at once on stripe buttons), hidden 150 ms after leaving or after 10 s, 30 s for longer ones. A dialog's
    help and the question marks beside settings stay.
  - Placement beside the owner or below the pointer, fitted to the screen.
  - Title, shortcut and description, wrapped at `HelpTooltip.maxWidth`.
  - The question marks beside settings (`ContextHelpLabel`): `form::context_help_for`.
  - A window of its own with the system's outline and shadow.
  - Links below the description keep the tooltip up while hovered.
  - Plain tooltip texts (`setToolTipText`), also by the place in their owner (`HelpTooltip::by_place`): half a second after the
    pointer rests on a part with another text, that one shows. A press, a drag and a shortcut's action hide them.
  - Titles with paragraphs, lists, and bold, slanted and code texts.
  - Any component can have one (`help_tooltip::tipped`). A part with its own shows that instead: a field's icon or button, but not the
    icon of a disabled field. Checked against 24 places in fields, combo boxes, spinners and check boxes of the reference.
  - On the fields of the Stash, Unstash, Reset and Tag dialogs, Amend, the run configurations, Search Everywhere's scope, the
    log's filters, a comparison's paths, the commits to push, the settings of the project and the last check for updates.
- **Checked:** position and pixels on the Project header, Commit view, Git log, Git tool window
  header, main toolbar, stripes, editor tabs, status bar, Search Everywhere header, branches popup,
  Find in Files field, line status popup, diff toolbar, find bar, the Rollback, Push and Stash
  dialogs, and the question marks in Settings | Appearance. The reset dialog's tooltips, one with a list in it, and that of
  the scope, light and dark: size and pixels.
- **Checked** by reading both sides: which parts of the Stash, Unstash and Tag dialogs have one, and their texts. The Stash dialog's
  message has none: IntelliJ gives its panel one, but the editor covers it.
- **Not checked** against the reference: when the paths, filters and commits to push show theirs.
  - A component's tooltip stays away while a Got It tip points at it (`setMasterPopupOpenCondition`); by a test only, as no tip in
    Jolt points at something with a tooltip yet.
- **Missing:**
  - Unchecked: staying up while the pointer is over a link (the debug port can't hover there).

#### IDE tooltips

- **Works:** `IdeTooltipManager` and `BalloonImpl` as `jolt_ui::ide_tooltip` and
  `jolt_ui::balloon`:
  - A lightweight balloon in the frame, below the mouse or above when it doesn't fit, centered and
    fitted with its shadow, in the tooltip colors and corners.
  - Shows 1200 ms after the mouse rests (500 ms soon after one hid), fades over 150 ms.
  - Hides at once on a move where the owner has no tooltip, 300 ms after a move away unless heading
    toward it, at once when the mouse leaves the owner, and on a press.
  - Used by the Git log's labels.
  - Editor hints (`jolt_ui::editor_hint`): shown at once, hidden by a key, scrolling, a press outside
    or 300 ms after the mouse moves away.

#### Got It tooltips

- **Works:** the tooltip itself, in `jolt-ui` (`got_it_tooltip.rs`) and the gallery; see the list of components the gallery shows.
  A middle or ⇧-click in it puts it off: it shows again another time, and the next one waits. The balloons with a label (messages at
  fields and in the editor) close so too, and when the window's size changes.
- **Works:** frames and dialogs show them, each until the user has seen it (`got.it.tooltip.ID` in the saved properties). The places so
  far are [speed search](#speed-search) after ⌘F and [the list of projects](#the-list-of-projects).
- **Differs:** Escape, Enter and Space close the speed search's when they are pressed, IntelliJ's when they are let go. Each window has its
  own row of waiting ones. Escape typed in a modal dialog closes the dialog; in IntelliJ it closes a tooltip behind it first.
- **Missing:** the places that show one for what Jolt doesn't have yet: comparisons as editor tabs, silent shelving, cleaning up
  branches. Popup windows (Recent Files, Recent Locations) don't show any. Left out: the inspections widget's, which asks to take part
  in a survey.

#### Expanded item hints

- **Works:**
  - `AbstractExpandableItemsHandler` as `jolt_ui::expandable_items` (`ExpandableItemsHandler`,
    shared by trees and the log table).
  - A window of its own past the view's edge, 10 ms after the mouse settles, while the window is
    active: the renderer at its preferred width over the row's background, and over both a `Borders.color`
    border, rounded with the selection's arc. The outer edge is cut without antialiasing.
  - No shadow (`MovablePopup`), so no macOS rim line through the text.
  - Can't become the key window: a click on it leaves the frame active.
  - The mouse can go onto it. What it does there goes to its item: a click selects the row, and doesn't reach what the hint covers.
    It closes when the mouse leaves it, unless back to its item.
  - Goes along with its item as the view scrolls, resizes or moves with its window, and closes once the item sticks out of the
    view above or below. The next move of the mouse gives it to the item under the mouse.
  - Follows the selection: arrow keys bring it to a cut-off row of a focused view; a click redraws
    it in the selection's colors; losing focus hides it.
  - A key press leaves the hover.
  - All trees but the two below: the log's branches, the Branches popup's rows and the Push dialog's commits too. The Git
    log's table, `JbList` (`ListExpandableItemsHandler`, the Unstash dialog's list), and
    `jolt_ui::table` (`TableExpandableItemsHandler`, the Git Remotes table), whose header shows
    cut-off column names too (`TableHeaderExpandableItemsHandler`, the mouse only).
  - Search Everywhere's results. A row of `listCellRenderer` (files, symbols, actions) isn't a `SelectablePanel` itself, so its hint is
    square and the row's whole width, the selection ending in it. Found text is one: its hint ends rounded with the selection.
  - A click on it is the item's even where the window under it is resized by its edges.
  - A table's hovered row blends a translucent hover color over the table's background, as
    `JBTable.prepareRenderer` does.
  - Its window losing the focus hides it and drops the key; each mouse move asks for the key again
    (`handleMouseEvent`), so the hint comes back.
  - The hint draws a copy of the cell's data, never reading the view (GPUI would run the view's
    delayed work in the hint's window).
- **Checked:** Project view root (hover, Up and Down onto it), a long log subject (hover, click,
  arrow keys, focus away, unfocused hover), the Unstash dialog's stash row, the Git Remotes
  dialog's URL cell at 400 wide (hover, click) and its Name header at the dialog's least width,
  the hint's edges on screen; the search history's list (hover, arrow keys), the only list popup
  that cuts its rows off (its hint's rounded end wasn't compared).
- **Checked** too: the Project view scrolled by 10 pixels at a time, then fast, and by parts of a pixel; the mouse moved after.
  The same in the Git log, by whole pixels and without the reference beside it.
- **Checked** too: Search Everywhere's files and found text, selected and not, in Islands Dark, and files not selected in Islands Light:
  the size, place and colors are the same, only letters' edges differ. In Jolt alone: a click on the hint opens the file, the other
  rows, the arrow keys, typing on, Escape.
- **Unchecked:** hiding when the window deactivates (the test window's activity is faked); scrolling on Linux and Windows.
- **Differs:**
  - It goes along at once; IntelliJ waits 10 ms after the last move, and so leaves it behind while it scrolls faster.
  - On macOS it shows one or two refreshes of the screen after its item: 4 pixels behind in a slow scroll with the trackpad, 20
    in a usual one, 40 in a flick.
  - On Linux, another window opens for each move.
  - IntelliJ draws an HTML label's text in the hint a device pixel lower than in its row; Jolt
    keeps the row's place.
- **Checked** too, in Islands Dark: a long branch in the log's branches and in the Branches popup, with a tracked branch and without,
  and a long commit in the Push dialog, selected and not. Size, place, colors and corners are the same, only letters' edges differ.
  The first two in Islands Light as well.
  By size and layout only: a long action of the Keymap page with its shortcuts, and a long bookmark in the Bookmarks popup.
- **None, as in IntelliJ:** Find in Files, the usages popup and Actions on Save, whose tables are as wide as their view. The settings'
  tree and the log's Select Paths to Filter by, which turn it off.
- **Selected cell:** the hint shows for it only when one row and one column are selected. Shift, or the menu shortcut key, and a
  click in another column select two, as does a press that goes on into it. 32 sequences of clicks, drags and keys leave the same
  rows and columns selected as IntelliJ's table (`table.rs`' tests).

#### Trees

- **Works:**
  - Rows, chevrons, the rounded selection joined across adjacent selected rows.
  - Single and multiple selection: Cmd/Ctrl click toggles, Shift click extends from the anchor.
  - Up, Down, Page Up, Page Down, Home, End, Left, Right, Enter, and Cmd+A (Ctrl+A off macOS) selecting every row; with Shift the
    moves extend the selection. The keys are the keymap's. Going to the parent without collapsing, and to the next and previous
    sibling, have no shortcut until the Keymap page gives them one.
  - Clicks select without scrolling the row into view; keys scroll to it, at the first and last row with the space around them.
  - A right click below the rows opens the menu for what is selected.
  - The changes trees with check boxes: a click anywhere left of the icon ticks a row and selects it.
  - The hint with a cut-off row's text goes with its tree.
  - Hover follows the mouse only (a key press leaves it).
  - Tooltips for rows (`set_tooltips`), and the icon that turns in the corner while a tree loads (`set_busy`), as the Push
    dialog's does.
  - A node that collapses closes those under it, unless [Advanced Settings](#advanced-settings-page) has it otherwise, and is selected
    if something under it was.
  - Rows as high as what they show (`Tree::set_renderer_size`), and cells for them with an icon, a prefix and texts that go on in
    further lines where the view is too narrow (`multiline_cell.rs`). Nothing in Jolt uses them yet; in IntelliJ the messages of a
    build do.
  - [Marks in the scroll bar](#marks-in-scroll-bars) for rows (`Tree::set_error_stripes`).
- **Checked:** the Select Paths to Filter by dialog; collapsing over seven selections, against the reference's tree; the keys in the Project, Bookmarks and Keymap trees;
  the keymap's actions on trees, tables and lists with one row and with several to select, against the reference's; cells with several
  lines at three widths in both Islands themes (the same pixels), and where lines break at six widths, in a unit test.
- **Checked** by reading both sides: the keys the Structure, Find and Hierarchy trees have of their own. In the Find tree Enter opens
  a file's row, which a double click folds.
- **Checked:** the turning icon in the corner against the reference in both Islands themes, with and without the focus: the same pixels
  and tooltip, and the same place in a tree that is scrolled.

#### Tree tables

`jolt_ui::tree_table` (`TreeTable`): a table with a tree in one of its columns, usually the first. The commit message inspections in
Settings are one.

- **Works:** everything a table has (header, moving and resizing columns, hints for cut-off cells, speed search, several rows
  selected); arrows and indents; expanding with a click on the arrow, a double click on the name, and Left and Right with one row
  selected; with several, and with Shift, those go from column to column; a disabled look, which leaves the arrows as they are. The
  speed search can also look through collapsed nodes, and expand to what it finds.
- **Checked:** the gallery's Tree table page against the reference in Islands Light and Dark (usual, hovered, focused, disabled): only
  glyph edges differ. What each press and key does, against the reference's (`tree_table.rs`'s tests).

#### Speed search

- **Works:**
  - In the Project view, the paths chooser, the changes trees (Commit view changes and staging
    area, log and push changes, rollback dialog) and the push tree. Typing a letter, digit or
    punctuation mark opens it; Cmd+F opens it empty.
  - `SpeedSearchBase`'s popup above the view's top left (below a dialog's title bar): search icon,
    text (red when nothing matches), blinking caret, "Search" placeholder.
  - The tree keeps focus and its selection stays drawn as focused.
  - Input methods: composed text underlined as JBR underlines it, matched as typed.
  - Tables share it (`speed_search/host.rs`). A table can search cell by cell, as IntelliJ's do, or by rows.
  - Escape, and Backspace on an empty text, look again from the selected row: with nothing selected the first row gets selected, and
    of several selected rows of a list or a table one stays so.
  - Matching as `SpeedSearchComparator(false, true)`, from the selected row down, wrapping;
    centering the match when hidden.
  - In the trees of the color schemes, live templates and inlay hints it finds what is in collapsed nodes too, and expands those
    (`set_search_expands`).
  - Each tree's texts: Project view names; changes trees' `getTextPresentation`; push tree
    repository names and `shortHash(subject)`.
  - Highlights: Project view names, all text in changes trees; none in the push tree and the
    chooser (as their renderers).
  - Keys: Up/Down to matches (wrapping), Home/End, Backspace, Cmd+Backspace (last word), Cmd+A
    (all matches), Cmd+V, Escape; Enter, Left, Right and page keys close it and go on to the tree.
  - Closes when the tree loses focus (also when another tool window activates).
  - Opened by its shortcut it says, until the user has seen that, that typing opens it too (`SpeedSearchActionHandler`).
- **Checked at 2x:** Project view, chooser, Commit view changes, log changes, push tree, and an IME
  composition: match, no match, empty, long pattern, Backspace, Cmd+Backspace, highlights, wrapping,
  Cmd+A, Escape, caret position. The tip after ⌘F, in the Project view and the push dialog.
- **Works in popups:** those of actions filter while typing (`ActionPopupStep.isSpeedSearchEnabled`, `ListStyle::actions`). Others do where
  IntelliJ's say so, as the scopes of Search Everywhere and the tool window's list of tabs. The git options, option buttons, drop-down
  links, the hidden tabs, the recent files and searches, and the folders of a file don't.
  - A number or mnemonic chooses its item as long as nothing is typed; that of a disabled item does nothing. An item keeps its number
    while others are left out.
  - **Checked** against the reference: typed numbers and letters in a numbered popup with a disabled item, and the Switch popup with a
    "t" typed, pixel by pixel. The other popups by reading both sides.
- **Differs (see fork-candidates):** a Space in the paths chooser both searches and toggles.
- **Differs, on purpose:** characters typed with ⌥, such as @ on a German keyboard, go into the search. IntelliJ leaves them out.
- **Missing:**
  - IME candidate window placement (checked only against gpui's request).
  - A caret in the typed text: in IntelliJ Home, End, ⌥ with the arrows, ⌘A, Delete and the other text actions act on it
    (`TextComponentEditorAction`). In Jolt it stays at the end, and Home and End go to the first and last match.
  - Against the reference on screen: the staging area's and rollback dialog's trees. What they search in is the same by reading both sides.
- **None, as in IntelliJ:** the Unstash list, Git Remotes and file nesting tables, and the log
  table (`vcs.log.speedsearch` is off by default).

#### Scroll bars

- **Works:** overlay and legacy styles as the system prefers. The overlay thumb shows on layout and
  on scroll and hides 700 ms later; in a modal dialog the frame's thumbs wait for it to close (see
  fork-candidates). A pane that only moves, as one in a page that scrolls does, keeps its thumb hidden.
  A pane in another keeps the wheel until its end, then the outer one scrolls; content tabs always keep it.
  A pane that only scrolls down stays where it is when swiped sideways.
  A press beside the thumb goes on by a page, then by more until the thumb is under the mouse, also when it is dragged further. With
  macOS set to jump to the spot that's clicked it brings the thumb there, as the middle button does off macOS and in editors. The
  right button does nothing on a bar. Where nothing scrolls there is no bar, and what would be under it has the mouse; only an editor
  always has its vertical one.
  Page Up, Page Down, Home, End and the arrows scroll the pane around what has the focus, but for the keys that it has itself: a
  settings page scrolls by Page Down while the focus is in a field or on a check box.
  A slanted swipe scrolls an editor or a text area one way only, the one it went further in the last 200 ms (`latching_scroll`).
  Where a pane has more to scroll to, its background can fade in at the edge, and a header can stay at its top (`gradient_viewport`):
  notifications, the conflicts of a shortcut, the settings' pages and their tree.
- **Checked:** which of these keys a button, check box, switch and field leave to the pane, and how far each one goes; the wheel over a list in a scrolled settings page: in it, at both ends, and where everything fits; the Select
  Paths to Filter by dialog; a tree with both bars (the vertical one goes down to the corner, except
  where bars take room from the content).
- **Checked** too: 144 steps of slanted swipes scroll an editor to the same place as in the reference after each one.
- **Differs:**
  - Trees, lists, tables and pages keep a swipe to one way by gpui's rule: the way it starts in, until it turns clearly.
  - Editors and text areas do so on Linux and Windows too, where IntelliJ doesn't while smooth scrolling is on.
- **Checked** too: fading edges on one side and on all, with bars at them, at the end and under a header, in Islands Light and Dark.
- **Not checked:** Linux and Windows; the jump and the wheel over a bar that takes room only by tests.

#### Marks in scroll bars

`jolt_ui::error_stripe` (`ErrorStripes`): colored marks in the scroll bar of a tree or another component, each for one of its rows, as
the editor's bar has them for lines. The Project view uses them for files with errors.

- **Works:**
  - Marks as wide as the bar, under its thumb. As high as a row's share of the bar, at least as high as Settings | Editor | General
    says for the editor's marks, or up to a height of its own, then at the top, the middle or the bottom of the share.
  - Where rows share a place, the mark with the highest layer shows. A row can have several marks beside each other.
  - The hand over a mark; a click on it selects its row and scrolls to it. F2 and ⇧F2 in the tree go to the next and previous marked
    row, and on from the other end.
- **Differs:** the marks change at once, also when rows open and close. IntelliJ waits 100 ms.
- **Checked** against the reference in both Islands themes: the bars of a tree with 30 rows and of one with 400 (the same pixels), and
  where five clicks lead.
- **Not checked:** the hand with a real mouse, Linux and Windows.

#### Dividers and collapsible groups

- **Works:** dividers between two parts, tool windows and a tool window bar are dragged with any button, from as far beside the line as
  in IntelliJ. The resize cursor stays, and nothing else reacts to the mouse, until the button is let go. A double click on the line
  itself puts it in the middle.
  A collapsible group opens and closes as any button pressed on its title is let go, wherever the mouse is by then, and by Space.
- **Checked:** against the reference: where each divider is taken, with every button, near and past the parts' least sizes; single to
  quadruple clicks on the line and beside it; clicks on a group's title with every button and modifier. In Jolt: the tool window areas
  and the bar's edge, with every button.
- **Not checked:** dividers with a real mouse; Windows and Linux.

#### Texts to select and copy

- **Works:** the texts of notifications, banners over an editor and in a panel, message dialogs and a commit's details can be selected and copied: by a drag, a double or triple click and ⇧-click, and with the keys of a text field. A drag that
  begins on a link selects, a click follows it. A notification's text can't be selected while it is folded, and a long one scrolls
  with the drag. On Linux the middle button pastes what is selected. In dialogs Tab goes to these texts too, elsewhere it passes over
  them. So can the text of [Quick Documentation](#quick-documentation). Each name of a branch or tag in a commit's details is a
  text of its own. ⌘T, ⇧⌘T and ⌘Space (Ctrl elsewhere) go through a text's links and follow them, where the keymap has nothing else
  for these keys.
- **Differs:** Select All copies the text alone; IntelliJ puts a line break in front of it. ⌘Space follows every link, IntelliJ's only
  those that are addresses of the web.
- **Checked:** against the reference: clicks and drags in and around the text, which keys move the caret, the look in both themes with
  a part selected, with and without the focus, a banner whose text is cut off, and the frame around links. In Jolt by tests.
- **Not checked:** a real mouse; Windows and Linux.

#### Main toolbar

- **Works:**
  - The project and branch widgets, highlighted while their popup is open. The settings button, and a stripe's More button, look
    pressed then.
  - The branch widget names the branch, or what the repository is in the middle of ("Merging main", "Rebasing topic"), and a tag
    or a short hash without a branch, with a warning sign then; long names are shortened, and the tooltip explains.
  - The project's color behind it, also in the themes without islands; "Use project colors in main toolbar" or Show Project
    Gradient in the right-click menu turns it off, which changes the hover colors too.
  - Narrow windows, down to IntelliJ's least size (340 wide): the names get shorter, then the right part is cut off.
  - The selected file, with "Always show full path in window header" or without editor tabs: its status color, its path as a
    tooltip, a click for the recent files, a middle or Shift click to close it. The window's title has the full paths then.
  - The button for [updates](#updates).
  - Focus Main Toolbar goes to the first widget. Tab and the arrows go round, with the main menu's button on Windows and Linux; Space and
    Enter do what a click does, Down too where there is an arrow; Escape goes back to where the focus was. Disabled buttons and the one
    for updates are left out, as in IntelliJ. A widget that goes away passes the focus to the one in its place.
  - What is in it, and in what order, can be [changed](#customize-toolbar).
- **Missing:**
  - Right-click menu entries listed but not working: Add Action to Main Toolbar, Change Project Color, Set Custom Project Icon….
  - The branch widget's arrows for incoming and outgoing commits; following a branch changed outside Jolt; "Version Control"
    without a repository, and the root's name in the tooltip with several.
  - The selected file's icon is by its name; IntelliJ shows a Java file's class icon.
  - The settings menu enables only Settings and Theme.
  - Run widget: Current File does nothing; running isn't ported.
- **Checked:** against the reference, the same pixels: Islands Dark and Light and the light theme with a dark header; the gradient
  on and off; every widget hovered, those with popups open; eight window widths from 340 to 1200; a file outside the project; no tabs; the tooltip;
  each widget focused, and with the mouse over it.
  On Windows, the places of all widgets, and the branch widget without a branch; its text is bolder in Jolt, which follows the
  system's contrast setting.
- **Not checked:** the main menu's button with the focus on Windows and Linux; a comparison in the tab; two open projects of the same name; the popups' edges on screen.

#### Customize Toolbar

`jolt_settings::customize_toolbar` (`CustomizationUtil.ToolbarCustomizableActionsPanel`, `AddActionDialog`, `BrowseIconsComboBox`), and
the changes themselves in `jolt_actions::customization` (`CustomActionsSchema`). The right-click menu of the main toolbar, its settings
menu and the menu of the toolbar over selected text open it.

- **Works:**
  - Adding actions, groups and separators after the selected row or into a selected group, by OK or a double click; removing them; moving
    them by the buttons, ⌥↑ and ⌥↓, or by dragging; the filter, whose arrows go through what it finds; the right-click menu.
  - An icon for an action: one of the general ones, another action's, or an SVG or PNG file, which has to be one. Menus and lists of
    actions show it too.
  - Restore Last State and Restore Defaults, Apply, OK and Cancel. The changes are kept with the settings for the whole app.
  - The main toolbar shows what was added after or between its widgets: actions with their state and tooltip, groups as a button with a
    menu, separators.
- **Missing:**
  - Other toolbars and the Menus and Toolbars settings page, so menus can't be changed. "Add Action to Main Toolbar", and the actions it
    offers. The other toolbars of Jolt don't show an icon that was chosen for one of their actions.
  - The widget of a merge or rebase and the targets to run on are listed, as in IntelliJ, but the toolbar never shows them.
- **Differs:**
  - A widget of the main toolbar that is added a second time shows only where it is first.
  - An icon from a file is made to fit into 16 points, in IntelliJ into 18.
  - What was moved or removed inside a group that was added itself is kept. IntelliJ loses it.
  - Left, Center and Right, which take no changes, can't be dragged either. In IntelliJ they can, and nothing comes of it.
- **Checked:** the dialog, Add Action and Choose Action Icon with their menus, tooltips and lists against the reference in Islands Light and
  Dark, 16 states: only letter edges differ, and which actions there are. The main toolbar with an action, a separator and a group added, in
  Dark at 1x. In Jolt that Undo in the main toolbar and Toggle Case in the toolbar over selected text are enabled when they can be used,
  and work. What the buttons, keys and filter do, saving and loading, by tests.
- **Not checked:** dragging with a real mouse; Linux and Windows; the box for the icon while it is disabled; the main toolbar's separator
  beside the reference in Light and at 2x.

#### Tool windows

- **Works:**
  - Project, Commit, Git, Find, Problems, Structure, Hierarchy, Bookmarks, Changes and Repositories have content; the others are empty
    and marked.
  - Changes ([Comparing commits](#comparing-commits)) and Repositories ([Repository at a revision](#repository-at-a-revision)) are only
    there, in the bar and the menu, while they have a tab.
  - Gear, header, tab and stripe menus list IntelliJ's entries: Dock Pinned, Float, Move to and Hide
    work.
  - Floating windows (`FloatingDecorator`) with the full header (in the title bar row on macOS), its menus and the rows',
    remembered bounds, kept floating when hidden. The first time they are as large as they were docked.
  - The macOS window buttons sit where the Java runtime puts them, in the frame and floating windows, normal and compact.
  - The line under a header, and the paler header in light themes. A view's name that doesn't fit the Project window's header ends
    in "...".
  - A middle or ⇧-click closes a tab where it can be closed, pinned ones too, and hides the window from its title or its only tab.
    On the empty part of a header ⇧-click hides all windows on the side, as ⌃ with either does anywhere on it. A double click there
    maximizes the window or restores it. ⌥-click on a tab or its button closes the other tabs.
  - Every tab's menu: Close Tab, Close All and Close Other Tabs, the next and previous tab, Show List of Tabs (⌃⇧↓), Close All of
    a group. The list opens under the tab; tabs in one, such as several files' histories, are a step of it.
  - Hide All (⇧⌘F12), which brings them back when chosen again, also after a restart; Hide Side, Bottom and Active (⇧Esc);
    Jump to Last (F12); Close Active Tab (⌃⇧F4); Maximize (⇧⌘') and Stretch (⌃⌥ and an arrow).
  - View | Appearance | Tool Window Bars hides the bars. ⌘ pressed twice and held shows them for as long.
  - Two tool windows share an area: above each other at the sides, beside each other at the bottom. A divider between them
    resizes both, and each keeps its share while the other is hidden.
  - Settings | Appearance: side-by-side layout on the left and right, widescreen layout, remember size for each tool window.
    "Move to" names and icons, and the drop areas, follow them.
  - Show Tool Window Names in Settings and in the bars' and buttons' menus. The bars are resized by dragging, from 40 (33 in
    compact mode) to 100 px, and keep their widths.
  - The More button moves to the other bar by its menu or by dragging. A "nothing found" balloon points at its tool window's
    button on either bar, or shows without a pointer while the bars are hidden.
  - Window | Layouts: named layouts of all projects, with the settings above. New, Save, Restore (⇧F12), Rename, Delete, and the
    default one. A project opened for the first time gets the active layout.
  - The areas keep their size when the frame is resized, and their dividers stop 30 px from the other side. While a window opens
    they keep their parts of it instead, until the first click or key: the system may maximize it or give it another size.
  - Dragging stripe buttons and headers (`ToolWindowDragHelper`): image follows the pointer, slots
    open, docking area highlight with "Move to …", drop moves it (kept across restarts), away from
    stripes it floats.
  - The IDE's shortcuts in a floating window too: those on tool windows and their tabs act on it, the others on the frame, which comes to
    the front if something in it gets the focus.
- **Checked** in Jolt only: ⌘E, ⇧⌘F, ⌘9, ⌘1 and ⌘0 in the floating Commit window.
- **Checked:** dragging mid-drag and after the drop, pixel for pixel. The panels' edges after hiding, restoring, stretching and
  maximizing, at the dividers' limits, and without the bars or the status bar; in every arrangement of up to five tool windows,
  from 640×480 to 1200×800, after switching between arrangements and layouts. Every drop area in four arrangements. The Layouts
  menu's entries; the New, Rename and Delete dialogs with and without their errors.
  The bars with and without names, at both width limits, normal and compact, light and dark: buttons, slots in 16 drags, menus,
  tooltips, the balloon on each bar and without one. Clicks on the titles, tabs and empty parts of headers with either button and
  every modifier; the Find and Hierarchy windows' tabs by a test only.
  Restarts of a window that is maximized, restored or plain, on Ubuntu 24.04 (GNOME) and Windows 11: the areas keep their widths.
- **Not checked:** the held ⌘ against the reference; maximizing a floating window; the window buttons at other zoom levels and in
  real full screen; Windows and Linux.
- **Missing:**
  - Tab doesn't go through what a tool window holds.
  - Marked: Dock Unpinned, Undock, Window, Help, Group Tabs; Speed Search in those without a tree, as Notifications and Terminal.
  - Windows: IntelliJ's own undecorated frame.
  - Dragged away from stripes the image stays the button's (IntelliJ shows a thumbnail).
  - A middle or ⇧-click on the first row of the background processes' popup cancels that process in IntelliJ.
  - Escape doesn't cancel a drag; a floating window can't be dragged onto a stripe.
- **Differs:**
  - IntelliJ waits only for a window on macOS that is about to be maximized (`ToolWindowPane.setWeight`) before it gives the areas
    their sizes, not for the other changes of size while a window opens.
  - The system's continuous corner curves vs Jolt's circular ones (a few pixels).
  - Restoring a layout that also turns widescreen off keeps the width of a side two tool windows shared; IntelliJ's comes out at
    random.

#### Navigation bar

- **Works:**
  - The path from the project to what has the focus: the editor's file and the symbols around the caret (from the language
    server), or what is selected in the Project, Structure or Commit view, or among the files of the log, the Changes and the
    Repositories window; a folder too. Of several it is the one selected first.
  - In the status bar, at the top, or hidden: View | Appearance | Navigation Bar, or a right click on the status bar. Show
    Members leaves the symbols out.
  - A click on a step lists what is beside the next one. Choosing a folder goes on inside it, through folders that hold just
    one; choosing a file or symbol opens it. A double click on a folder selects it in the Project view.
  - Typing in the list filters it.
  - Jump to Navigation Bar (⌘↑), also with the bar hidden: it then floats over the editor.
  - Keys: ←, →, Home and End change the step, ↓ opens its list, Enter goes on, Escape goes back; cut, copy, paste, rename,
    copy, move and delete work on the step or on the list's selection.
  - The context menu of steps and of the list's rows.
  - Too long a path scrolls to its end, by the wheel or a thin bar too.
- **Missing:**
  - Selecting several rows of a list.
  - In the context menu: Find Usages, Safe Delete, Override File Type, Local History.
  - The bar in detached editor windows.
  - Java's class names and package icons.
- **Differs:**
  - The bar follows at once; IntelliJ waits up to 300 ms.
  - Backspace takes back a typed letter where IntelliJ's deletes the file.
- **Checked:** against the reference: the bar and its lists in all places, light and dark, hovered, selected, filtered, with
  nothing found, 420 to 1200 wide; the entries of the menus; what closes the floating bar.
- **Not checked:** the lists' edges on screen, the floating bar over other tool windows than the Project view, Windows and
  Linux.

#### Status bar

- **Works:**
  - Position (opens Go to Line), line separator, encoding and read-only toggle, in detached windows
    too.
  - The frame's title from project and tab (`ProjectFrameHelper.updateTitle`).
  - Background tasks (`InfoAndProgressPanel`): the first one's text and bar, how many more there
    are, its cancel button, a tooltip; a spinner where there is no room. Without the bar, see
    [View modes](#view-modes).
  - The indents widget: what new lines get and why, and its popup ([EditorConfig](#editorconfig-and-indents)).
  - In a read-only file the line separator is grey, and neither it nor the indents open a popup or light up.
  - A widget dragged to another place stays there, also after a restart. Its image follows the pointer, an empty place shows where it
    lands, and Escape puts it back. Settings' "Drag-and-drop with Alt pressed only" goes for it too.
  - Focus Status Bar goes to the first widget, or the background task before them. Tab and the arrows go round, past those that are
    disabled; Space and Enter do what a click does; Escape goes back to where the focus was. A widget that goes away passes the focus on.
  - "Column" while the editor selects columns.
  - View | Appearance | Status Bar hides it, and Status Bar Widgets each widget, as the right-click menu does. That one also
    hides the widget under the mouse.
  - The Processes popup (a click on the task, or Show Processes): every task with its bar, details
    and cancel button. It moves, resizes and keeps its place. Escape, the title's button or the
    last task's end close it; Tab and Space reach the cancel buttons.
- **Missing:**
  - The widgets File System Sync, Power Save Mode, Git Branch and Memory Indicator, and Status Text.
  - The description of the menu entry under the mouse, which shows there when the navigation bar is elsewhere or hidden.
  - Only language servers and their installation show as background tasks; Git's, search's and
    others don't yet.
  - Auto Show of the Processes popup, pausing tasks, the indexing banner in the popup, progress in
    the Dock icon.
- **Checked:** the task and the popup against the reference, dark and light: one and several
  tasks, hovered, stopping, finished, long text, 1400 to 520 wide, the popup's edges on screen.
  The hovered widgets, their places as one goes away, and "Column", dark. Each widget hovered and focused, dark and light; pressed (as
  hovered); in a read-only file; a drag to three places, its image and the drop; the task and its cancel button focused.
- **Not checked:** "Hide" for the widget under the mouse: the reference's menu leaves it out for made-up mouse events, though its
  source adds it; the edges and shadow of a dragged widget's image on screen; the way of Tab beside the reference, which can't take the
  focus while it isn't the active application; the popup's title while focused, dragging and resizing the popup with a real mouse, a popup
  that scrolls, Windows and Linux.

#### Notifications

- **Works:** balloons, raised by Git and for language servers that aren't installed. The mouse over one is an arrow, or a hand
  over its links and the text that expands it; what is behind it gets no clicks. Links and buttons react a few pixels
  around them too. Three show at once; older ones are folded into a line under the next of their kind ("2 more
  notifications"), and a window too small for them shows fewer. A long text is shortened, and its arrow shows it whole: ten lines
  of it, the rest scrolls. A middle or ⇧-click anywhere in one closes it, ⌥-click (Alt) on the close button all of them. Its two
  buttons have tooltips. A button and a link too long for it are shortened, with their texts as tooltips. One can have a help icon
  after its links, whose tooltip explains more.
- **Checked:** against the reference, light: a balloon with a button and a link, its links hovered and beside them; the cursor at
  900 points of it and at 296 of the main window.
- **Checked** too, light and dark: each kind, with links, with a button and a link, with more actions than fit, and without any; a button, a
  link and both too long to fit, and which of them get a tooltip.
- **Checked** too: the help icon after two links, after "More", alone, and its tooltip.
- **Not checked:** the underline of links in tool windows' balloons; the help icon in dark.
- **Checked** too, in the reference: with the menu of the ⋮ button open, the buttons still react to the mouse, one click on the close
  button closes both, and the menu goes when its balloon does. The buttons stay while the mouse is on the part of the menu over the
  balloon, and go on the rest of it.
- **Checked** against the reference, light and dark: the line for older ones, for one and for two kinds, and which of six rows of
  notifications it folds; a text of 14 lines shortened and whole, one of eight whole.
- **Differs:** over a button the mouse is always an arrow (see fork-candidates). A middle click on the line for older ones leaves no gap.
- **Missing:** the Notifications tool window is empty, so the line for older ones can't open it yet; the balloon's Settings opens an
  empty page.

#### About

- **Works** (`AboutDialog`, `crates/jolt/src/about.rs`):
  - The version, when it was built (canary with the time), its commit, the system and its architecture. "Built from source"
    without a commit where nothing is known of the build. The build's date and commit come from the packaging workflow.
  - From the application's menu on macOS, Help elsewhere, and Find Action. There is only one at a time.
  - The texts can be selected and copied. Copy and Close, or ⌘C (Ctrl+C) on a button, copies them with the whole commit, the
    graphics card, the number of cores and on Linux the desktop.
  - The link to the open-source software opens a table with the name, version and license of each crate in the program and its
    plugins, and of the fonts and other files (`jolt_ui::software_list`). The build script lists the crates.
- **Differs:** no build number, runtime, plugins or registry values, of which Jolt has none or lists none. Each license in an
  expression has its own link, to its text at spdx.org.
- **Checked** against the reference, light and dark, with the reference's texts: sizes, places, texts, colors, the hovered link, which
  component has the focus, and the table's rows at the start, in the middle and at the end.
- **Checked** in Jolt on Ubuntu (Wayland): from the Help menu, as the first dialog, the table, its keys and what is copied.
- **Checked** in Jolt on Windows 11 (ARM): from the Help menu, as the first dialog, the hovered link, the table, and Escape in both.
- **Missing:** on Ubuntu the table is in Inter, not in the desktop's sans-serif font (Noto Sans). gpui's font library takes the first
  name of fontconfig's last list, installed or not; [its pull request 97](https://github.com/RazrFalcon/fontdb/pull/97) corrects that.
- **Not checked:** on Windows, what is copied.

#### Crash reports

- **Works:**
  - When Jolt panics and ends, another copy of the program shows it in a dialog as IntelliJ's "IDE Internal Errors": the
    message, the line, the version, the system and the backtrace, with a field for a comment (`crates/jolt/src/crash.rs`).
  - Report on GitHub opens a new issue in the browser, filled in. Restart opens the projects that were open, with the text that
    wasn't saved; the dialog stays until Jolt has a window, and tells when it can't start. Copy Details, which says so in a
    balloon; Close, Escape.
  - The home folder's path shows as `~`.
  - A panic that Jolt survives shows nothing; it is in the log.
- **Missing:**
  - Crashes without a panic, such as in a graphics driver, and a program that hangs.
  - Panics that Jolt survives have no icon in the status bar (`IdeMessagePanel`).
  - On Windows, the backtrace of a released version has no names, as those are in a file that isn't shipped.
  - The report holds the first 5000 characters or so, as GitHub refuses long addresses; Copy Details has it all.
- **Differs:** one error at a time, so no list of errors or attachments; no account or privacy policy, as nothing is sent.
- **Checked** (in Jolt only): on macOS, a panic in the main thread and in another one, unsaved text after Restart, a Restart that
  fails, Copy Details, dark and light, the least size; on Windows, the dialog in front with the focus, Report on
  GitHub and Restart.
- **Not checked:** against the reference, which has no error to show.

#### Log file

- **Works:**
  - Jolt logs to `jolt.log` in `~/Library/Logs/Jolt` on macOS and in `log` of the folder for caches elsewhere (canary in its
    own), as IntelliJ does with `idea.log`: a new file at 10 MB, and 12 old ones (`crates/jolt/src/log_file.rs`).
  - It begins with the version, the system and the folders, has messages from INFO up, and panics with their backtraces.
  - Help | Show Log in Finder (Explorer, or the file manager).
  - A build from source also logs to its terminal, and so does any with `RUST_LOG`, which sets the levels as well.
- **Missing:** Help | Collect Logs and Diagnostic Data, Debug Log Settings, and the freezes and memory use that IntelliJ logs.

#### Opening from outside

- **Works:**
  - `jolt [--line N] [--column N] PATH…` in a terminal opens folders as projects, and files in the open project whose folder they are
    in, the innermost of several, else in [Scratch](#scratch). A path that isn't there is told in a dialog and in the terminal. `jolt`
    alone opens the folder it is started in, or shows Jolt.
  - Only one Jolt runs. Another start hands its command line to it (`DirectoryLock`, `crates/jolt/src/instance.rs`). If it doesn't
    answer within 5 seconds, a dialog tells so. Stable and canary run beside each other.
  - An installed Jolt doesn't keep the terminal: the command ends once Jolt has the paths or goes on by itself.
  - macOS: Open With in the Finder, and folders and files dropped on the icon, also as what Jolt starts with. Of several folders the
    first opens, as in IntelliJ, and files go where the command line opens them.
  - Tools | Create Command-Line Launcher tells which folder to add to the `PATH`, or that the command is there.
- **Missing:** the options `--wait` (for `EDITOR`), `--edit`, `--temp-project`, and the commands `diff` and `merge`. On Wayland the running Jolt may only
  ask for attention instead of coming to the front, as the other one's activation token isn't handed over.
- **Differs:** a file after a folder may also be named from that folder: `jolt project src/main.rs`. A file in no open project
  goes to the one last used in IntelliJ, and from the file manager every file does.

#### Trusted projects

IntelliJ asks in a dialog before a project opens, and leaves out what is off in safe mode. Jolt opens the project at once and says what
is off (`trusted_projects.rs` and `workbench/safe_mode.rs` in `jolt-workbench`).

- **Works:**
  - A project not seen before opens in safe mode. "Safe Mode" is in the toolbar, where the branch will be, and in its popup are the
    folder, the address of the Git remote, Trust Project, Stay in Safe Mode and a check box to trust all projects beside it. The
    answer is kept in `trusted-paths.json`; the nearest folder with an answer counts.
  - A [worktree](https://git-scm.com/docs/git-worktree) that isn't the repository's own folder has a question of its own, as it can have
    anyone's branch: trusting the project doesn't include it, also when it is in the project's folder. IntelliJ goes by the folder there,
    and trusts every worktree that it creates. The popup has the branch, and its check box trusts all worktrees of the repository, new
    ones too, which a check box on the [page with all of them](#all-worktrees-of-a-project) undoes. In a trusted folder nothing is asked.
  - The popup opens by itself once, when the project is first looked at. Escape or a click elsewhere closes it and leaves the
    question open. The focus is on Stay in Safe Mode then, so that what is being typed can't trust the project, and on Trust Project
    after a click on "Safe Mode".
  - In safe mode Git and the language servers don't run, so nothing in the repository's configuration does: no branch, change bars or
    file colors. Commit, Git and Problems say so, with a link to the popup, and trusting brings everything back at once.
  - Tab, arrows, Space, Enter and Escape in the popup, and the folder's path in a tooltip over its name. "Trust Project…" in Find
    Action opens the popup too, in the middle of the window if there is no toolbar.
- **Missing:**
  - Run and Debug don't open the popup, as they do nothing yet.
  - The Trusted Locations settings page, and forgetting an answer.
  - Trust of single files.
  - How many commits of a worktree aren't in the main branch, in its question.
  - On Windows, the check box that adds the project and the program to Microsoft Defender's exclusions. Left out for now, maybe
    added later: Jolt isn't signed, and Defender could take an unsigned program that asks for this for malware.
  - Selecting the popup's texts.
  - The "Error loading project" notice, as Jolt loads no project configuration files.
- **Checked:** dark and light, with the list of projects open and folded, the popup from the toolbar, a tool window and Find Action, its
  keys as the system sends them, its tooltip, a long path, a narrow tool window, and without the main toolbar. `several_projects` in
  `crates/jolt` has the popup that opens by itself.
- **Not checked:** the popup with real focus on the Mac's screen; Windows and Linux.

#### Recent projects

- **Works:** recorded, listed in the project widget and in File | Recent Projects; Close Project. Started without a project, as from
  the Dock or the Start menu, Jolt opens the one that was in front last, if it still exists, and lists the others that were open.
- **Missing:** Manage Projects.

#### Several projects in one window

IntelliJ has a window for each project. In Jolt they share one, which shows one of them; the others go on behind it.

- **Works:**
  - Opening a folder adds it to the window. Next and Previous Project Window, the project widget and the Window menu switch.
  - Each project keeps its focus, notifications, recent searches and windows (Find in Files, floating tool windows, dialogs that
    aren't modal), which hide with it. The title and the main menu are those of the project in front.
  - What ends in a project behind is told there. Files are saved in all projects, on closing, on leaving Jolt and when idle.
  - Close Project shows the one after it, or the one before the last. Closing the window closes all of them and ends Jolt.
  - The next start lists them all in their order, also after an update or a crash, and when it is started with a folder or a file.
    Only the one in front is loaded; the others load once they are selected (IntelliJ opens all of them). Closing the last loaded
    one loads another. One whose folder is gone leaves the list at the start, or says so when it is selected.
- **Missing:**
  - On Windows and Linux, a project's other windows stay when another one comes to the front.
  - A project that was loaded stays so until it is closed.
  - Open tabs and the layout are saved when a project closes, when another application comes to the front and at the end, but not
    when Jolt is killed or when Linux ends it with SIGTERM, as at a logout. IntelliJ saves them when idle too
    (`SaveAndSyncHandlerImpl`), and SIGTERM ends it properly.
- **Checked:** `several_projects` in `crates/jolt`; in the running program with two repositories, a fetch that ends behind, and Find
  in Files open; restarts with five projects, with a folder, a file and the arguments of an update, and a folder that is gone.
- **Not checked:** the hidden windows on the screen itself (the program says that they are hidden); Windows and Linux.

#### The list of projects

Jolt's own, at the left of the window (`project_sidebar.rs`). It has no counterpart in IntelliJ.

- **Works:**
  - Open, folded to icons, or hidden, kept for all windows. It is folded at first, and a [Got It tooltip](#got-it-tooltips) at the
    button says once that the button shows the names. A button in the main toolbar goes between the first two and brings a
    hidden list back; a right click on it or on the list has all three.
  - Its lines are a [tree](#trees)'s, with the same height, indents, arrow and keys as in the project view: Left goes from a project to
    its computer and collapses that, Right expands it. It differs where the lines stand for what the window can show
    (`Tree::show_opened`): one click opens, the project in front is highlighted, and the line that the keys are at has a ring.
  - A project: its icon, name and branch. Click shows it; ✕, middle click and Shift+click close it;
    right click has Close, Close Others, Pin, Copy Path and Reveal, and the line stays marked while that menu is open. Resting on it shows its folder, branch and changed files, or that it
    isn't loaded or is in safe mode.
  - A closed project stays in the list, in gray: the three used last, and the others after Show N more. Click opens it; ✕ and
    Remove from List in its menu take it out of the recent projects.
  - The [worktrees](https://git-scm.com/docs/git-worktree) of a repository are below its own folder, whoever made them and wherever they
    are (`project_sidebar/worktrees.rs`). They are read from Git's files, without running it, and again when Jolt is activated or one
    is added, removed or switched to another branch.
    - A project with worktrees has the arrow, and collapsed, their number. They are collapsed at first; one
      that opens expands its project. While it is collapsed, the project is highlighted for the worktree in front.
    - The open ones are first, then those used last, three in all. Show All N below them and Show Worktrees in the project's menu open
      the [page with all of them](#all-worktrees-of-a-project), for which that line is highlighted.
    - A line has the branch. If a program made up its name (`agent-a074cbb1`), it has the message of the last commit there instead, and
      without a branch the name of the folder.
    - Click opens a worktree, ✕ closes it, and right click has Open or Close, Copy Path, Reveal and
      [Delete Worktree…](#new-worktree-and-delete-worktree) The project stays in the list while
      one is open, and Remove from List takes its worktrees out of the recent projects too. One that git or an agent has deleted is
      no recent project any more.
    - The worktrees have the settings of the repository's own folder (`ProjectProperties`), its color, and its name and icon in the
      toolbar, beside their branch. Each has open files, bookmarks, tabs of the log, the layout of the window (at first that of the
      repository's own folder) and a commit message that is being written for itself.
    - Pinning and moving a project takes its worktrees along. The field finds them by name, branch and folder.
    - + on a project's line and New Worktree… in its menu [make a worktree](#new-worktree-and-delete-worktree) of it, open or closed. The menu's entry is
      disabled in safe mode and without a commit.
  - Pin, a button beside ✕ (blue once it is pinned) and an entry in the menu, keeps a project at the top, open or not. A closed one has no ✕ there. Next Project
    and Previous Project go by the same order as the list.
  - [Groups](#groups-of-projects) are folders for projects in the list only.
  - The field at the top finds projects by name, branch (but `main` and `master`), group and path (`ProjectWidgetSpeedsearchFilter` has
    name and path): the open ones,
    then the closed ones, with the folder of those and of what only it finds. Up and Down go through them, Enter opens the one with the
    ring around it (the name typed, else the first that starts so, else the first), and Escape or the field's x brings all back. In the
    empty field Up and Down go to the list, and Escape to where the focus was.
  - Folded to icons, it has the pinned and the open projects, open worktrees with the sign of a branch at the project's icon, and a button opens a popup with all of them under such a field. This computer's icon is the
    first one.
  - A click on the computer's name shows [its home](#this-computers-home), and its line is highlighted then. The arrow collapses its
    projects.
  - + opens a folder, clones a repository or makes a group. The gear is there instead of at the toolbar's right end, and the project widget has no
    arrow.
  - View | Appearance | Projects has the three ways as well, and Focus Project List: Up, Down, Home and End go through the list, Enter
    and Space show a project, Alt+Up and Alt+Down move it as dragging does, Delete closes it, Escape goes back to where the focus was.
    Typing goes to the field, or folded to the projects with that text ([speed search](#speed-search)). Find Action has all four.
  - Dragging a project up or down changes the order, which is kept: a pinned one among the pinned ones, an open one among the other open
    ones. Closed ones are in the order in which they were used. A line shows where it goes, Escape ends it, and the list scrolls near
    its ends.
  - A folder dropped on the list opens as a project.
  - Dragging its edge changes the width, from 200 to half of the window; a double click there takes the first width again. The width is
    kept, and in a smaller window the list takes half of it at most.
  - Without the main toolbar, or with the menus' names in it, the list has the buttons itself.
- **Missing:** a shortcut for View | Appearance | Projects | Focus Project List, until one is set in Settings | Keymap.
- **Checked:** all three ways, in the dark and light themes, compact mode, a 340 wide window, without the toolbar, and with the
  Windows header in its three menu modes; every click, drag and menu above. Left out (`sidebar none` on the debug port), the window is
  the same pixel by pixel as without the change. In Ubuntu 26.04 (GNOME) with a real mouse and keyboard, on Wayland and X11: the hint,
  the menus and popups with typing in them and closing by a click outside, the keys in the list, dragging a project, the edge and a
  folder from the file manager. In Windows 11 the same, and the three menu modes with the list open, folded and hidden. The search field
  and the popup with one on macOS, with the system's own key events (`several_projects` in `crates/jolt` has the field too). The list as
  a tree with worktrees, its menus and the search field also in Windows 11 and Ubuntu (its menus on Wayland and X11), with a real mouse
  and keyboard.
- **Not checked:** popups with real focus on the Mac's screen. The search field with an input method.

#### Groups of projects

`groups.rs` and `project_sidebar/grouping.rs`. IntelliJ has groups on its Welcome screen, without any in another (`ProjectGroup`).

- **Works:**
  - A group has projects and other groups, which come first. Nothing moves on the disk. A project is in one group or in none, with its
    worktrees, and stays in the list like a pinned one, open or not; it has no pin.
  - New Group in the menu of +, of a group and under Move to Group in a project's menu makes one, after those beside it, and its name is
    typed in the line. Enter and a click elsewhere keep the name, Escape and an empty one leave the one before, and a dialog refuses that
    of a group beside it. The focus goes back to where it was. In the folded or hidden list this opens the list. F2 and Rename do the
    same later.
  - Dragging a project onto a group puts it there, and between its projects at that place. Onto this computer's line, or among the pinned
    projects, takes it out and pins it; among the other open ones, takes an open one out. A group goes into another one, above or below
    it (the upper and lower quarter of its line), or on this computer's line out of all. `RowDrops::placed` has the rule, for both lists.
  - Move to Group has all groups with those that they are in, "Clients / Harbor Lab", a check mark at the project's, and Remove from
    Group. Alt+Up and Alt+Down go past the next one beside it.
  - A click or Enter shows a group's page (`no_project/group.rs`): the groups and projects in it, in the home's table with its keys and
    menus, Open All and Close All, and how to add a project while it has none. The toolbar has the group's name, with the list of
    projects under it while the sidebar is hidden. Once the group is deleted, the page of the one around it shows, or the home.
  - The arrow, a double click, Left and Right expand or collapse it, which is kept. Collapsed it has the number of all projects in it,
    and is highlighted for the one in front. It has a folder's icon, also while it is named, and its name is gray while nothing in it is
    open.
  - Right click, or ⋮ under the mouse: Open All, Close All, New Group, Rename, Delete Group. Those that Open All opens load once they are
    selected, as after a start. Delete asks if there are projects, which go to the group around it, or are pinned; so does the Delete key.
  - In the folded list a group is a frame around its icons with an arrow at the top, or collapsed a tile with squares in the colors of its
    first four projects, or a folder while it has none. Everything above works there too, and its menu has Expand and Collapse; the
    tooltip has the name with those of the groups around it.
  - Next Project and Previous Project, and the open projects after a start, go by the list's order, those in groups first.
- **Missing:** groups in [the home](#this-computers-home)'s table, which has the projects in the list's order; a tooltip for a name that
  is cut off; a collapsed group doesn't expand while something is held over it.
- **Checked:** on macOS, dark and light, open and folded, with groups in groups: every drag, menu, key and dialog above.
  `several_projects` and `jolt-workbench` have tests. In Windows 11 and Ubuntu making and naming one, dragging into it, its menu,
  its page, the double click and the folded list.

#### Scratch

The scratch files' folder, opened as a project is (`scratches.rs`, `no_project/scratch_files.rs`). Jolt's own: IntelliJ shows
[scratch files](#scratch-files) in every project only.

- **Works:**
  - Scratch is the first line under the computer's name, and the second icon of the folded list. It is always there, also while a
    search finds it by name. A click opens it; + under the mouse, or New Scratch File in its menu, asks for the language of a new file
    there. The menu also has Reveal in Finder.
  - Its window has the files in the Project view, under "Scratch", and tabs and a layout that are kept like a project's. The next start
    shows it if it was in front.
  - New has File and Directory there, without Scratch File, which would make a file in the same folder. ⇧⌘N and + do.
  - It isn't a project: it is always trusted, never asks, has no Git, so neither Commit nor Git among the tool windows, and isn't
    among the recent projects, in the home's table or its number of open ones. Next Project, Previous Project, Close Other Projects
    and Close All Projects leave it out. When the last project closes the home shows, not Scratch.
  - Opened Files, below the scratch files in the Project view, has the files that are open there but are elsewhere on the disk: those
    from the file manager or a terminal that are in no open project (`opened_files.rs`). The newest is at the top, with its folder in
    gray. They stay there once their tab is closed, 50 at most, until Remove from Opened Files in their menu, which closes the tab and
    leaves the file. One that is gone isn't shown. Renamed, they stay; moved among the scratch files, they are such a file.
  - New makes a file among the scratch files, also with one of Opened Files selected. Language servers don't get the opened files, and Git
    only those in a trusted folder.
  - The home has the three files changed last, with their folder and when that was. A click opens one in Scratch, Show All opens Scratch.
    New Scratch File is a button there, and its shortcut works.
- **Missing:**
  - The home doesn't have the opened files.
  - Find in Files and Go to File don't look in the opened files.
  - Opening the folder of an opened file as a project from its menu.
  - The scratch files on the home aren't reached by the arrow keys.
- **Differs from the design:** Scratches and Consoles stays in each project's Project view.
- **Checked:** on macOS, dark and light, the list open and folded, a narrow window; every click above. `several_projects` has a test.
  In Windows 11 and Ubuntu the line, its window, a new file, the folded list and the home's section. Opened Files on macOS: from a
  terminal, also as what Jolt starts with, dropped on the list and on an editor, its menu, renaming, dragging into Scratch, a restart. In
  Windows 11 and Ubuntu from a terminal, its menu and a restart.
- **Not checked:** Opened Files from the Finder, the Explorer and the file manager themselves.

#### All worktrees of a project

`no_project/worktrees.rs`, for repositories with hundreds of them, as agents leave them behind. Jolt's own.

- **Works:**
  - A table with the last commit's message, the branch, the changed files and commits to push, the size and the last use of each
    worktree, the open ones first, then those used last. Without changes it says Merged if the main branch has all commits. The links
    are those of [the home](#this-computers-home). Narrow, columns are left out.
  - The main branch is the one of `origin/HEAD`, else `main` or `master`, else the one in the repository's own folder. A branch that was
    squashed or rebased when it was merged counts as not merged (`jolt-git`'s `worktree_commits.rs`).
  - Changes and sizes are read for the rows in view only, two and one at a time, and what was read last shows until then.
  - The field finds worktrees by message, branch and folder, and the buttons beside it show all, those not merged or those merged.
  - Click, middle click, Shift+click and right click do the same as in the list. Under the mouse there are Close and Delete Worktree….
    Up, Down, Page Up, Page Down, Home and End, Enter, Space, Delete and Show Context Menu; typing goes to the field, whose Up, Down and
    Enter are the table's. Once the selected one is deleted, the one in its place is selected.
  - Delete Merged… deletes all worktrees whose commits are in the main branch, but those that are open, locked or have changed or new
    files, after a question with how many go and stay. Its check box, ticked at first, deletes the branches too, but protected ones.
    The page says how far it is, with Stop, and it goes on while something else shows (`merged_worktrees.rs`).
  - Trust all worktrees, including new ones: unticked, those that were only trusted by it are asked about again, and the open ones go
    back to safe mode. Those with an answer keep it.
  - In a project in safe mode git doesn't run: no changes, nothing is told to be merged, and nothing can be made or deleted.
- **Missing:** sorting by a click on a column, selecting several rows, locking and unlocking. In a window narrower than about 400 the
  filter's last button is cut off.
- **Checked:** on macOS with 214 worktrees, dark and light, 340 to 1400 wide; click, right click, Up and Down, the field, Delete Merged…
  the trust check box, the buttons of the filter, the keys, New Worktree…, closing by ✕, middle click and Shift+click, and Delete by
  its button and its key. `several_projects`, `jolt-git` and `jolt-workbench` have tests. In Windows 11 and Ubuntu the page and Delete Merged….
- **Not checked:** Stop on screen.

#### New Worktree and Delete Worktree

`new_worktree_dialog.rs` and `worktree_operations.rs`, from IntelliJ's `git4idea.workingTrees`. What starts it: the list of projects, the
branches popup (for the repository and for each branch and tag), the Git menu, and the action by name.

- **Works:**
  - The branch or tag it starts from, a new branch, the project's name, which follows the branch until one is typed, and the folder it
    is put into: the one of last time, or beside the project. All of IntelliJ's checks, and its texts for them.
  - `git worktree add` in the background with Cancel, which leaves neither the folder nor the branch. The new project opens in front.
  - A branch that another worktree has: the question whether to make it anyway. What fails is told in a notification.
  - Trust, Jolt's own: a new branch from the default branch, or from one that is open in a trusted folder, is trusted. Any other
    worktree opens in safe mode with its own question, which the dialog says, unless all worktrees or its location are trusted. For
    such a one git runs without hooks, `core.fsmonitor` and filters other than Git LFS's.
  - Delete Worktree… in the menu of a worktree in the list: one question, Jolt's own, that counts the changed files, commits without a
    branch and other worktrees in the folder that will be lost, and says that an open project will be closed. Its check box deletes the
    branch too, with the number of its unpushed commits, unless it is protected, the default one or in another worktree; the
    notification can restore it. Main comes to the front for a worktree that was there. IntelliJ's second try on Windows, when a
    program still has the folder open.
- **Missing:** the group Copy Local Project Setup with `.worktreeinclude`, the setup script, the box for the repository in a project with
  several, the banner about submodules, completion of the new branch's name, and help. Locking, unlocking and
  pruning worktrees; git tells that a locked one can't be deleted.
- **Checked:** the dialog, its list and the question in the dark theme against the reference, pixel by pixel, with and without a new
  branch; the Tab order, errors, a narrow window, and the light theme. Deleting an open worktree with its branch. `several_projects`, `new_worktree_dialog` and `jolt-git`'s
  `worktrees` have tests.
- **Checked** in Windows 11 and Ubuntu: a new branch from `main`, the message without a name, and deleting a worktree that is open.
- **Not checked:** on Windows and Linux the list of branches, and the second try.

#### This computer's home

What the window shows without a project in front (`no_project.rs`), where IntelliJ has its welcome screen. Jolt's own.

- **Works:**
  - A click on the computer's name in the list of projects shows it, with "This Mac", "This PC" or "This Computer" in the toolbar. The
    projects stay open, and the next start shows the one that was in front. It is also there before the first project and once all are
    closed, which the next start remembers.
  - Jolt's logo, Open Folder…, Clone Repository… and New Scratch File. Under the table are the last [scratch files](#scratch).
  - Three bars (`no_project/usage.rs`): the memory of Jolt with all that it has started and how many projects are open, and how full the
    computer's memory and disk are. They count as Activity Monitor, GNOME's System Monitor and Windows' private bytes do, and are
    read every three seconds while Jolt is active.
  - A table (`no_project/table.rs`) of the projects in the list, with branch and when each was used last: the minutes within the last
    hour, then the day. A worktree that Jolt hasn't opened has git's time, and its branch only if that isn't its name. The eight
    closed projects used last show, and the others after Show N more. Projects of the same name have their folders beside it. In a narrow
    window the columns that have no room are left out.
  - Its Changes column has links (`no_project/changes.rs`): "3 changed files", counted as in the project's card, opens the project with
    the Commit tool window, and "2 to push", the commits that the branch's upstream lacks, with the Push dialog. A loaded project
    updates its counts by itself. Git reads the others, two at a time, when the home comes up and when Jolt is activated, and what it
    said last shows until then. It doesn't run in a project that isn't trusted.
  - The Memory column has what a project's language servers use. The rest is Jolt's, which projects share.
  - Before the first project the table has the repositories on this computer, the last changed first. They are
    looked for down to four levels below the home folder, for five seconds at most, up to 50. Hidden folders, the system's
    (Documents, Desktop, Downloads, Library, … on macOS and Windows) and those that tools fill (`node_modules`, `target`, …) are
    left out.
  - A row does what its line in the list does: click opens, middle click and Shift+click close, right click has the same menu, and under
    the mouse there are New Worktree…, Pin and Close. The arrow shows a project's worktrees there and in the list.
  - Up, Down, Home and End go through the table, Enter and Space open, Left and Right collapse and expand, Delete closes, and
    the keymap's Show Context Menu opens the menu.
  - Next Project and Previous Project go to the first and the last open one. What needs a project in front is disabled in the main menu.
  - A folder can be dropped on the window. The list of projects, the toolbar's update button and Settings work as with a project.
- **Missing:**
  - The design's section for what runs.
  - Speed search and dragging in the table; the list has both.
  - Search Everywhere, and the quick switches (Theme, Keymap, View Mode) in the gear's menu.
  - A tooltip over a name or branch that is cut off. The progress of an update's download.
- **Checked:** on macOS, dark and light, the three ways of the list, windows 620 and 1280 wide, with projects open, all closed and
  before the first one; the clicks, menu and keys above.
  In Windows 11 and Ubuntu the bars, the table before the first project and with worktrees, and the links of the Changes column.
- **Not checked:** dropping a real folder on macOS; popups with real focus on the Mac's screen.

#### Projects on a server

Jolt's own (`project_sidebar/servers.rs`, `connect_dialog.rs`, `open_folder_dialog.rs`, `workbench/cut_off.rs`). [remote.md](remote.md)
says how it works below that. The servers are Linux on x64 and arm64.

- **Works:**
  - The + menu of the list has Connect to a Machine…. The dialog takes a host, `user@host` or a name of `~/.ssh/config`, whose hosts it
    lists, each also with `:port`, and has a check box to forward the SSH agent. It uses the computer's `ssh` with its configuration, keys and agent.
  - The dialog shows the host key's fingerprint, and asks for passwords, passphrases and codes. For a server that Jolt connects
    to by itself, a dialog comes up with only the question.
  - Jolt copies its worker to the server at the first connection and shows how much of it is there.
  - The list has the servers below this computer, each with its projects and groups. Beside the name is "SSH", "Not connected",
    "Connecting…", "No connection" or "Cannot connect". In trouble a line says when Jolt tries again, with Try Now, or what is wrong, with
    Details, and the projects are gray. The folded list has a dot at the server's icon.
  - A server's menu: Open Folder…, Clone Repository…, New Group, Connect or Disconnect, Stop Jolt on Server…, Edit Connection…, Remove from the List…. Disconnect saves and closes
    its projects. Removing deletes nothing on the server.
  - A click on a server opens its home: user, host and system, or what is wrong with the connection, and the table of its projects. It has buttons
    to clone a repository and to open a folder.
  - Open Folder on a Machine… shows the folders in columns, with an icon for repositories. Left and Right go between the columns, a
    double click or Enter opens. The path can be typed, Tab completes it, and one that doesn't exist has a red outline. New Folder…
    makes a folder in the selected one.
  - Clone Repository clones on the server, with the Git credentials there. Fields for folders, here and in New Worktree, Find in Files, Move
    and Copy, take paths of the project's machine, complete them and choose from its folders in the same columns.
  - Commits, the log, search and worktrees work as on this computer. The worktrees of a server are listed below their project, which is
    remembered for the next start.
  - The trust question names the server.
  - Actions that need a file of this computer are hidden: Reveal in Finder, Open In and the path popup. In Select In the entry is disabled.
  - After Jolt quits, the language servers of a server's projects go on for 30 minutes. If a project is opened again by then, its
    language server is ready at once. Closing the project, Disconnect and Stop Jolt on Server end them.
  - A dropped connection is taken up again without a restart. Files can be edited for 30 seconds, then they are read-only, with a banner
    over the editor and the lock in the status bar. Unsaved text stays and is saved after that. The toolbar has the server's name in the
    color of the trouble; a click tries again or shows the details.
  - Before the first connection a page in place of the tool windows and editors says that Jolt connects, or why it can't, with Try Again
    and Edit Connection….
- **Missing:**
  - Dropping files on a server's project from Finder, and dragging its files out.
  - On a Linux server, a file that is open in the editor from an excluded folder, which the Project view doesn't show, is only read
    again when the window comes to the front.
  - Path completion in Jolt on Windows uses `\` for a server's paths too.
  - Scratch files of a server, and moving projects between groups of different machines.
  - Renaming a server, as its name is part of the paths of its projects.
  - The table's "Last used elsewhere" on the page without a connection, and the bars for memory and disk on a server's home.
  - The branch and the last change of a repository in the folder dialog.
  - Clicking the lock in the status bar without a connection does nothing, and its tooltip doesn't say why.
  - Projects on Windows and macOS servers.
  - Two Jolts that are connected to a server at the same time each start their own language servers. After a crash of Jolt, the old ones
    stay for up to three hours beside the new ones.
- **Checked on screen:** all of the above in dark, and the list, the banner and the folder dialog in light, with an Ubuntu 26.04 server on arm64 over SSH with a key, and with connections that
  `ssh` refuses or that drop.
- **Checked with the server:** its network gone for 28 seconds and the server asleep for 40, both without a restart of the session or
  rust-analyzer; the system's limit of watches reached; rust-analyzer after a restart of Jolt, after closing its project and after Stop.
- **Not checked:** passwords and codes with a real server, sleep of this computer, the UI on Windows and Linux, and other language servers than
  rust-analyzer on a server.

#### Clone Repository

Jolt's own dialog and screen (`clone_dialog.rs`, `cloning.rs`, `no_project.rs`); the git command and the shares of its steps in the
progress are IntelliJ's (`jolt-git/src/cloning.rs`).

- **Works:**
  - From the + menu, the screen without a project, and Clone… in the main menu, with or without a project.
  - The dialog has the address (a pasted `git clone …` too) and the folder, which is named after the repository until it is typed.
    It says when the address isn't one or the folder is taken, and Clone is disabled then.
  - The project is in the list at once with its percentage. Its screen has git's line, a bar and Stop; other projects can be used
    meanwhile. Submodules are cloned as well.
  - Stop, ✕, middle click and the row's menu end it, and git takes away what it had made. So does leaving Jolt.
  - After a failure the screen has git's words, Try Again (also Enter) and Edit…, which is the dialog as it was filled in.
  - When it is done the project opens, in front only if its screen is shown. Like any other it is in
    [safe mode](#trusted-projects) at first.
- **Missing:**
  - Signing in and unknown host keys: git asks nobody, so the clone fails with its message.
  - IntelliJ's list of addresses used before, shallow clone, and the check of git's version.
  - The text of a failure can't be selected or copied.
  - Leaving or restarting Jolt stops a clone without asking, and the list of clones isn't kept for the next start.
  - Close All Projects and the next and previous project's window are disabled while a clone's screen is shown.
- **Checked:** clones over a slowed-down connection and one that is refused, with every way above to start, stop and repeat them; dark and light, the three ways of the list, a 700 wide window, the Windows and Linux headers.
  In Ubuntu 26.04 and Windows 11 a clone from a folder. In Windows also Stop and leaving Jolt during a clone from a server that doesn't
  answer: git ends with the programs it started (`jolt_env::kill_tree`), and the folder is gone.

#### Compact mode

- **Works:** switches at once, without a restart:
  - The theme's compact values: heights of buttons, fields, combo boxes, toolbars, table and tree rows, menu and popup rows, popup
    titles; insets and indents.
  - Main toolbar (height, icons, font), tool window bars and titles, editor tabs, status bar.
  - Gutter, Find and Replace bars, banners, parameter info.
  - Commit window, Git log's rows, the Git dialogs' command fields, Settings.
- **Missing:** the update badge's sizes, Combined Diff's and the debugger's (Jolt has none of them); the Windows and Linux title bar's.
- **Differs:** open editors and toolbars take the new gaps at once; IntelliJ's keep the old ones until they are reopened.
- **Checked:** normal and compact against the reference, dark: main window, Git log, Commit window; Settings | Appearance, Editor
  Appearance and Keymap; Find and Replace bars; Merge, Rebase, Pull, Push, Reset, Stash, New Tag, Update Project, Remotes; Find in
  Files; compact only: Search Everywhere, Recent Files, Branches, File Structure. Light, compact: main window, Appearance, Reset,
  Merge, Replace bar, a context menu, the Copy dialog with its lists, the main toolbar's widgets in a window that isn't active.
- **Not checked:** themes without islands, a custom font, 1x screens, Windows and Linux.

#### View modes

- **Works:**
  - Distraction Free Mode (View | Appearance, Quick Switch Scheme | View Mode): only the editors under a narrow title bar, the text
    centered by the right margin, the caret row across the whole width. Tool windows close and come back afterwards.
  - Its options (bars, tabs, line numbers, gutter icons, guides, …) are swapped as a set: what is changed in the mode is there again
    the next time. The mode is kept over a restart.
  - Presentation Mode: full screen at a scale of its own (175 %, or as set on the Appearance page), with only the main toolbar and the
    editors; no tabs, bars or folding arrows. Tool windows come back as they were once neither mode is on, and the window leaves full
    screen unless it was in it before. Off after a restart, as in IntelliJ.
  - Zen Mode: distraction free mode in full screen, where the narrow title bar goes too.
  - Toggle Center View (in Search Everywhere, without a shortcut): only centers the text.
  - Centered text with soft wraps wraps at the right margin.
  - A window in full screen opens in full screen again.
  - Without a status bar, background tasks show over the editors at the bottom right: up to three pale panels with text, bar,
    details and cancel button.
  - View | Appearance | Toolbar hides the main toolbar and leaves the narrow title bar with the project's and file's names.
  - A frame that isn't active is dimmed: toolbar, tool window bars, status bar and the project's color.
- **Missing:** line numbers in the text's color on lines with a background of their own; the window buttons that IntelliJ draws into its
  toolbar in full screen on macOS (Jolt leaves their place empty, and the system shows its own at the screen's top).
- **Differs:** the text is centered a frame late while the window is resized; the
  pale text over the editors is a little darker in the light theme.
- **Checked:** the same pixels as the reference, dark and light: the mode with a text file, a Markdown file, four widths, a split, the
  Annotate column, line numbers and gutter icons turned on; the toolbar off; the frame dimmed and not. The View Mode popup.
  Presentation mode with text, Java and Markdown files at 100 %, and at 175 % to a pixel; both modes together; Center View; soft
  wraps; one to four tasks, one of them ended, a cancel button hovered, only the status bar hidden.
- **Checked in Jolt alone:** the modes in every order with a stand-in for full screen, docked tool windows coming back, a restart in
  full screen, cancelling a task, the panels giving way to the Processes popup.
- **Not checked:** real full screen on any system, the tasks above a notification or a tool window at the bottom, the window buttons'
  place in the narrow title bar, themes without islands, the bars held open with ⌘, Windows and Linux.

#### Window buttons on Windows and Linux

- **Works:**
  - Frames: the window's icon, minimize, maximize or restore, and close, in the main toolbar and in the narrow title bar. None in
    full screen.
  - Linux: GNOME's or KDE's icons by the desktop's icon theme, plain, hovered, pressed and inactive, with tooltips. On GNOME and KDE
    the desktop's setting says which buttons there are, their order and side.
  - Linux: a drag on the toolbar moves the window, a double click maximizes or restores it, its edges resize it, and it has a border.
  - Linux keeps the window manager's title bar where IntelliJ does: tiling window managers, WSL, an unknown desktop. Dialogs and
    floating windows keep it everywhere but on Wayland without one (GNOME), where they have the header that Windows dialogs have.
  - Windows: the system's own icon font, sizes and colors, IntelliJ's hover color. The system moves the window by the toolbar's empty
    part, and maximizes or restores it at a double click.
  - The icon's menu: Restore, Minimize, Maximize, Close. Message dialogs have their close button.
- **Missing:**
  - The option to keep the system's title bar (Merge main menu with window title).
  - Windows: popups can't be moved by their titles (Switcher, Recent Locations, File Structure and others), and the buttons have no
    tooltips, which the system's do.
  - X11 without compositing: the system's title bar stays, as gpui has it.
- **Checked with the mouse:**
  - Linux: every button, its looks, moving, double click and resizing on X11 with Xfce's and GNOME's window managers; KDE's icons;
    a tiling window manager's name.
  - GNOME on Wayland and labwc, with the debug port's clicks: buttons at the right, at the left and only close; the header of Settings.
  - Windows Server 2025: every button, moving, double click, the icon's menu, Settings; dark and light, beside a window of the system.
  - macOS: the same pixels as before.
  - Windows 11 beside the reference: the buttons' places, icons and colors in the active window.
- **Not checked:** the reference on Linux, and its hovered, pressed and inactive buttons on Windows; snap layouts; screens with other scales; floating
  editors and tool windows there; message dialogs' close button, which was only tried on macOS.

#### Zoom IDE

- **Works:**
  - Zoom In, Zoom Out and Reset (⌃⌥=, ⌃⌥-, ⌃⌥0) between 70 and 200 %, with the balloon that tells the scale and resets it; not while
    a modal dialog is open.
  - The Zoom popup (View | Appearance | Zoom IDE…, Quick Switch Scheme | Zoom): each scale is tried out while it is selected, and
    Escape brings the old one back. What is under the mouse stays there.
  - Everything scales, open windows included. The frame, dialogs, tool windows and floating windows keep their place on the screen;
    docked tool windows keep their width.
  - The scale is kept over a restart. A dialog larger than the screen is cut to it.
  - [Presentation mode](#view-modes) has its own zoom, set on the Appearance page or by zooming in the mode.
  - Dialogs and popups remember a place and size for each scale, and for presentation mode.
- **Missing:** the Accessibility page, whose Zoom list is a third way to choose the scale.
- **Differs:** Jolt scales everything exactly. IntelliJ rounds each size and font apart and leaves some gaps unscaled (a menu's, the
  editor tabs' margins, the project widget's), so popups and dialogs are a few pixels wider or narrower there, and editor lines a
  little lower (42 instead of 44 px at 200 %).
- **Checked:** with the reference, dark: the frame at 125, 150 and 200 %, the balloon, the Zoom popup, Settings, New Branch, Merge,
  Find in Files, Recent Files, Color Scheme popup, the editor's menu, a tooltip, the zoom field's errors. In Jolt alone: menus, lists,
  completion, tooltips, row hints, dragged tabs and a floating tool window at 70 to 150 %, restarting at 125 %.
- **Not checked:** on screen (window edges and shadows, resizing by the border), the list of an input method, several screens, light
  popups, Windows and Linux.

#### Editor color scheme

- **Works:**
  - Any of the seven schemes with any theme: chosen in Settings | Appearance (on Apply) or Quick Switch Scheme, kept over restarts.
  - Each theme remembers the scheme last used with it; "Theme default" marks its own.
  - Own schemes, made and changed on the [Color Scheme pages](#color-scheme-pages).
  - What keeps the theme's own colors, as in IntelliJ: tabs, file status colors, trees, one-line fields. Popups over the editor
    (completion, documentation, usages) use the scheme only where it is as dark or light as the theme.
- **Checked:** pixels with the reference: a dark scheme in the light theme with one editor, two splits, a Java file and the
  completion list; a light scheme in the dark theme on the settings page. By eye: a light scheme in the dark theme, a detached window.
- **Not checked:** documentation and usages popups in a scheme of the other darkness, themes without islands, Windows and Linux.

#### Sync theme with OS

- **Works:** the preferred theme and editor color scheme for a dark and a light system, from the button beside Sync with OS.
- **Missing:** Get More Themes… (marked).
- **Checked:** the button's tooltip and four menus against the reference, dark: places, sizes, pixels.
- **Not checked:** the system changing while a menu is open; Linux and Windows.

#### Quick Switch Scheme

- **Works:**
  - Switch (⌃`) and its popups: Editor Color Scheme, Theme, Keymap, View Mode, Tool Window Layout, [Zoom](#zoom-ide); also from
    View | Quick Switch Scheme…, View | Appearance and the settings button's menu.
  - The question whether to change the theme as well, when the scheme's darkness is the other one.
  - Compact Mode as a toggle in View Mode and the View menu.
  - The [view modes](#view-modes).
- **Missing (greyed out and marked):** Code Style Scheme; Install Keymap…; Get More Themes….
- **Checked:** against the reference, light and dark: places, sizes and pixels of all; dark: the question. Answers Yes, No and Escape.
- **Differs:** "Classic" for the keymap named after the product, so it sorts second.
- **Not checked:** Windows and Linux.

#### Presentation Assistant

- **Works:**
  - Popups over the bottom of the window name each action and its shortcut as it is performed: from the keyboard, the menus, list popups,
    Search Everywhere and the buttons that have an action with an id. Caret movements and typing aren't named, as in IntelliJ. Once a
    modal dialog that the action opened has closed, they name that action.
  - The shortcuts of a second keymap beside them, each with its label, written as on its own system.
  - They fade in and out, stay while the mouse is over them, and can be dragged elsewhere. The button that then shows beside them has a
    menu with their size, their position and the settings.
  - Settings | Appearance & Behavior | Presentation Assistant: on or off, size, duration, position, both keymaps and their labels. The
    toggle is in Search Everywhere and in Quick Switch Scheme | View Mode.
  - In the gallery, on the page Presentation popups.
- **Missing:**
  - Mouse shortcuts, and some buttons whose tooltip is Jolt's own text, aren't named.
  - An action that isn't ported isn't named from the keyboard.
- **Differs:** the lists of keymaps are sorted as on the Keymap page, with "Classic" for the one named after the product. The offer to
  install the plugin with the macOS keymap isn't needed, as Jolt has all keymaps.
- **Checked:**
  - Against the reference, light and dark, but for the edges of letters: the popups in three sizes, with one and two keymaps, after eight
    actions and seven buttons (places, sizes, texts); the button and its menu; dragged ones; the settings page with and without the second
    keymap and after a drag, and its four lists.
  - The texts of the 1,524 actions that both know: 40 differ, most of them because they are set while the program runs.
  - By tests: the drag, the fading, the menu, dialogs, the options kept over a restart.
- **Not checked:** dragging and the fading with a real mouse; Windows and Linux.

### Editor

| Feature | What it is | Status |
|---|---|---|
| [Text editing](#text-editing) | Typing, selection, undo, clipboard | Partial |
| [Smart keys](#smart-keys) | Paired brackets and quotes, indenting on Enter, unindenting on Backspace | Partial |
| [Usages at the caret](#usages-at-the-caret) | Highlighting where the thing at the caret, or the selected text, is used in the file | Partial |
| [Tags](#tags) | Ending tags in HTML, XML and JSX, and editing both at once | Partial |
| [Matching brackets](#matching-brackets) | Highlighting the pair at the caret and moving between brackets | Partial |
| [Comments](#comments) | Comment with Line Comment and with Block Comment | Partial |
| [Multiple carets and column selection](#multiple-carets-and-column-selection) | Editing several places at once | Partial |
| [Find and replace](#find-and-replace) | Search bar in the editor | Partial |
| [Folding](#folding) | Collapsing regions | Partial |
| [Soft wraps](#soft-wraps) | Wrapping long lines | Partial |
| [Invisible characters](#invisible-characters) | Control codes, special spaces and the like shown by their names | Partial |
| [Indent guides, whitespace and sticky lines](#indent-guides-whitespace-and-sticky-lines) | Editor decorations | Partial |
| [Breadcrumbs](#breadcrumbs-of-the-editor) | The bar with what the caret is in | Partial |
| [Line operations](#line-operations) | Move, duplicate, join, split, sort and change case | Partial |
| [Clipboard history](#clipboard-history) | Paste from earlier copies | Ported (file editors only) |
| [Extend Selection](#extend-selection) | Grow and shrink the selection | Works |
| [Editor tabs and splits](#editor-tabs-and-splits) | Tabs, preview tabs, pinning, splits, detached windows | Partial |
| [Encodings and line separators](#encodings-and-line-separators) | Detecting and preserving encodings and separators | Partial |
| [EditorConfig and indents](#editorconfig-and-indents) | `.editorconfig` files, and the status bar's indents widget | Partial |
| [Saving and recovery](#saving-and-recovery) | Saving, external change detection, crash recovery | Partial |
| [Write-protected files](#write-protected-files) | Making a file writable before it is changed | Works |
| [Actions on save](#actions-on-save) | Reformatting, optimizing imports and cleaning up when saving | Partial |
| [Scratch files](#scratch-files) | Files outside the project | Partial |
| Large file viewer | Read-only paged viewer above 20 MB | Todo (documents are already marked) |
| [Live templates](#live-templates) | Expandable code snippets | Partial |
| [Postfix templates](#postfix-templates) | Code put around the expression before a dot | Partial |
| [Editor context menu](#editor-context-menu) | Right-click menu in the editor | Partial |
| [Gutter menu](#gutter-menu) | Right-click menu in the gutter | Partial |
| [Editor settings](#editor-settings) | Editor, appearance and font pages | Partial |
| [Inlay hints](#inlay-hints) | Inline type and parameter hints | Partial |
| [Code lenses](#code-lenses) | Rows above declarations that tell about them | Partial |
| [Image viewer](#image-viewer) | Opening images in the editor | Partial |

#### Image viewer

- **Works**
  - PNG, JPEG, WebP, GIF, BMP and ICO open as read-only pictures. The toolbar shows dimensions, format, bit depth and file size.
    Invalid image data shows an error. The editor's 20 MiB input limit applies.
  - Animated GIF and WebP play automatically, following frame delays and loop counts. Copy uses the displayed frame.
    The minimum delay is 10 ms. Decoded frames are held in memory within GPUI's image budget. Oversized animations show an error.
  - Zoom in and out, actual size, fit, pinch, Ctrl-wheel, scrolling, chessboard, pixel grid, border and color picker.
    Copy puts the original pixels on the clipboard without the grid, background or zoom.
  - SVG keeps the text editor with a live preview. The tab bar switches between source, both and preview. Click the selected
    split button to switch between side by side and stacked.
- **Checked**
  - Compared the image, toolbar, help tooltip, context menu, color picker and error panel with the Community build.
    Transparent PNG pixels matched at actual size and 2×. At 4× with grid and chessboard and when fitting a large PNG,
    some channel values differed. The largest difference after fitting from actual size was six at 1400×1000 and four at
    752×550. Text antialiasing and the shared toolbar hover and pressed colors differ too.
  - Both frames of two-color GIF and WebP fixtures matched still references at actual size and 2×.
    The Community viewer itself displayed just the first GIF frame.
  - Compared scrolling by arrow key and wheel and all four SVG layouts. Exercised zoom and grid shortcuts, pinch,
    copy with alpha, file reload, SVG edits, invalid input and the Rename, Move and Copy File dialogs in the test instance.
- **Missing**
  - Playback controls, image settings, custom external editor paths, Set Background Image, Find Usages,
    Safe Delete and Local History. Some file actions and submenus are unavailable in the image popup.
  - SVG uses GPUI's native SVG renderer. Browser-specific content, the extra preview menu and exact layout, zoom and
    focus behavior still differ. The color picker differs in width and modality.
  - Further interaction checks include double, middle and modified clicks, dragging, focus by Tab, Enter, Escape,
    Delete, typing, overflow and split editors. On-screen checks of separate windows and their shadows need an unlocked session.

#### Text editing

- **Works:**
  - Plain text editing.
  - The view follows the caret both ways, keeping a line above and below it and three columns beside it.
  - Home goes to the text, then the line's start; End skips trailing spaces first (Smart Home).
  - Page Up and Down scroll a page, then move the caret; the end of the text is centered; Select All
    leaves the view.
  - Select All, Select Line, a triple click, commenting and Copy with nothing selected leave the caret where it is. Moves and
    selections go on from there, or from the selection's ends, as in IntelliJ.
  - Dragging a selection past an edge scrolls, faster farther away; clicks never scroll.
  - In the gutter: a click leaves the caret alone (in distraction free mode it selects the line), and with Shift it selects up
    to the line. Dragging over line numbers selects whole lines, from the icons the text from the line's start.
  - Line actions take lines joined by folded text as one.
  - Selected text has the color scheme's own text color, if it sets one.
  - What changes the text elsewhere (a rollback, a quick fix, another half of a split, undo) leaves the caret and selection
    with their text and the caret's row at its height; with the caret out of view, the first row.
  - Undo and Redo take the caret and the selection back to where the change left them, if they moved since, and change the
    text only the next time. In a split's other half too.
  - Typing is one step until something else is done, even a move and back or a click; so are tabs in a row.
  - The Edit menu names what they come to ("Undo Typing", "Redo Move Line Up"), and nothing where IntelliJ has no name for it
    (Replace, Unwrap).
  - Copy or Cut with nothing selected takes the caret's line; Paste then puts it above the caret's line.
  - On Linux a middle click in the text pastes what was selected last in any program (`EditorPasteFromX11`), and what is selected in
    an editor can be pasted that way elsewhere, once the mouse button is up. By a test only.
  - Paste indents the lines to where they go: in code by the indentation the first line should have, in plain text
    below the caret. On a comment line they go on as comments. In a string they are escaped, and split over
    several where the language joins them; copying from a string unescapes.
  - Each caret pastes what the same caret copied, else a line each.
  - Dragging the selected text moves it, or copies it with ⌘ (Ctrl elsewhere): within an editor, to another one of the
    window, and between the halves of a split. The caret shows the place, and on macOS an outline follows the pointer; Escape
    cancels. Can be turned off.
  - Once the mouse leaves the window the system takes the text on, to other windows of Jolt and, as a copy, to other programs
    (not on X11). Text that other programs drag goes into an editor in the same way.
  - Moves by words stop where Settings > Editor > General > Caret Movement has it: at words' starts, ends or both, and at
    line breaks or not.
  - Cut to Line End (⌃K) and the other kill ring actions; cuts in a row join in the clipboard.
  - Delete to Line Start and End, Transpose, Start New Line Before, Hungry Backspace, paragraph moves, Select
    Line, Swap Selection Boundaries, Convert Indents, Fill Paragraph, Unique Lines, Duplicate Entire Lines.
  - Scroll to Center, Top, Bottom, and by a line or column; moving the caret with the view; the page's first and last line.
  - Overwrite mode (Insert, or Toggle Insert/Overwrite in Find Action), for each editor: what is typed goes over what is there,
    up to the line's end, and brings no brackets, quotes or indents. The caret is a block, or a bar if it is a block otherwise.
    Enter goes to the next line, and adds one only after the last.
  - Sticky Selection (Toggle Sticky Selection in Find Action; a shortcut in the Emacs keymap only): every move of the caret selects
    from where it was switched on, until the text changes, it is copied, or Escape.
- **Checked:** against the reference: the caret's place and the view after each of these keys, in a file with
  long lines. Dragging only in Jolt.
- **Checked:** pasting against the reference: 90 pastes in plain text (15 differ, as below) and 200 in Java (31 differ:
  the formatter's double indentation of arguments, statements where only members can be, and the caret after
  replacing a selection by whole lines). Undo gives the text back in all of them.
- **Checked:** dropping against the reference, 112 drops and their undo: the same but for the caret after a drop on the
  dragged text itself. The press, outline, Escape and splits only in Jolt, as its drags can't be driven.
- **Works:** copied text has its colors for other apps (HTML and RTF, `rich_copy.rs`), those of the active color scheme
  or another; Copy as Plain Text; Copy as Rich Text while copies are plain otherwise.
- **Checked:** the copied HTML and RTF against the reference, 72 selections in plain text and 48 in Java (HTML only, also in
  another scheme): the same but
  for two with Chinese characters, and identifiers, which Jolt colors. Read back from the clipboard by another program.
- **Differs:** characters the editor font lacks are copied in that font; IntelliJ names its own substitute.
- **Checked:** moves by words against the reference in Java: all 30 choices of stops, 1976 moves, none differ.
- **Checked:** the text actions against the reference: 38 places in Java each, Fill Paragraph in plain text.
- **Checked:** the scrolling actions against the reference: 25 in a row, with the same scroll and caret after each.
- **Checked:** carets inside of selections against the reference: 3,300 sequences of moves, edits, undo and comments in plain
  text, Java and HTML (2 differ, by which end stays), 189 keys typed over a selection, 77 clicks and drags, 44 in the gutter
  (also over folded and wrapped lines, and in distraction free mode), 192 line actions on folded lines (4 differ, by the
  caret's place), and the looks of 10 selections.
- **Checked:** undo step by step against the reference: 31 sequences in plain text and in Java, with moves, selections,
  several carets and pairs, 6 with clicks and drags, 4 in a running live template. None differ. Splits, servers' changes and
  the find bar only in Jolt. The names in the Edit menu after 59 changes and 33 completed statements: the same.
- **Checked:** overwrite mode and sticky selection against the reference: 950 random runs of actions and keys in plain text and Java; the caret's looks in 7 places, light and dark
  and with the block caret on; 16 clicks and drags with sticky selection; a letter typed with the suggestions open.
- **Checked:** 63 editing and moving actions from every place in 9 plain texts, with nothing and with three ranges selected
  (31,752 cases), against the reference: the same text, carets and selection but for what is listed here. About 205 actions in
  18 texts in 11 languages: none fails or hangs, and Undo gives the text back.
- **Not checked:** these with several carets; dragging over wrapped or folded lines; the outline against the reference; text
  dragged to and from other programs with a real mouse on any system (tests and the debug port's `textdrag` on macOS only).
- **Differs:**
  - In overwrite mode Enter never changes a line; IntelliJ still closes an open `{` there.
  - With sticky selection Cut cuts, Start New Line leaves the text alone, and a double click selects up to the word's end. In
    IntelliJ Cut only copies, Start New Line deletes from the selection's start on, and a double click takes far more.
  - Pasted code keeps its own shape below the first line; IntelliJ's formatter indents each line anew.
  - Lines copied with several carets and nothing selected go above the caret's line as they are; IntelliJ indents all
    but the first by the caret's column.
  - Start New Line Before leaves a blank line as it is; IntelliJ fills it with the indentation.
  - Unique Lines keeps the right lines selected, and the caret in its line.
  - Cut to Line End at the text's end leaves the clipboard alone.
- **Missing:**
  - Fill Paragraph in Markdown, Python and other code.
  - Breakpoints on line numbers, and the option for it; the gutter's clicks count on them.
  - Dragging text to other programs on X11, which gpui can't yet. Moving it there, which IntelliJ offers and few programs take.
  - A drag that hasn't left its window: over another window in front of that; the outline sliding back after a drop that did nothing.
  - The pointer's plus sign for a copy, which macOS also shows over another window of Jolt that the text moves to.
  - Colors with copied text on Linux and Windows (the clipboard gets plain text); colors in text dragged or pasted.
  - Java's text blocks when pasting. Python's own rules: splitting strings and expressions on Enter, `self` for a method, a
    docstring's parameters, pasting and joining lines, and their settings page.
  - Focusing the gutter.
  - Scrolling to the bottom doesn't scroll sideways.

#### Line operations

- **Works:**
  - Duplicate Line puts the caret at the name of the variable, function or type that the line declares, in every language that
    declares any (`names.rs`); elsewhere, and with the caret in the name, in the same column.
  - Move Line, Duplicate, Delete, Sort, Reverse, Unique, Toggle Case.
  - Join Lines: line comments become one, or a block comment before code; a joined comment stays in the right margin;
    ` * ` goes; blank lines go; at several carets.
  - In Markdown, lines of one quote lose the second one's `>`, and lines of different quotes stay apart.
  - Split Line indents as Enter does and keeps the caret.
- **Checked:** against the reference in Java, 38 to 41 places each. Duplicate Line's caret in 120 lines of Java, shell, JSON, YAML,
  TOML, XML, HTML, CSS and Markdown, and with several carets, folds and undo; the other languages go by the same rule unchecked.
- **Differs:** Join Lines puts one space between code but inside `()` and `[]` and before `.`, `,` and `;`. IntelliJ asks
  its formatter.
- **Missing:**
  - Joining a declaration with its assignment, removing braces, joining strings (IntelliJ's Java rules).
  - Splitting inside an expression doesn't use a continuation indent.

#### Moving statements and elements

- **Works:** by the syntax tree, without a server, in Rust, Go, Java, JavaScript, TypeScript, C, C++, C#, PHP, JSON and Python:
  - Move Statement takes the whole statement, declaration, `match` arm, `case`, `catch`, field or argument at the caret.
  - Statements go in and out of blocks and get their indentation; blank lines go by one at a time. They stay in their
    function. A branch without braces gets them when a statement goes into it.
  - A `}` on its own line takes the next statement into the block, or leaves the last one out.
  - Declarations take their doc comments and attributes along, and go in and out of an `impl`, `mod` or nested class
    where they can be. A method with `self` stays in its `impl`.
  - Commas are put right, also an enum's `;` in Java.
  - Python: by the indentation, into and out of `if`, `else`, `def` and the like; `pass` is added or removed.
  - Move Element Left/Right: arguments, parameters, type arguments, operands, modifiers, tag attributes.
  - Several carets, selections, undo. Elsewhere Move Statement moves lines.
- **Checked:** with IntelliJ's own test files: 93 of 118 in Java, 129 of 142 in Python and 15 of 17 in JSON give the same text;
  the others come from the differences below or are code with syntax errors. In the app against the reference: 24 moves in Java, with the same text and carets. Every
  line of 120 source files moved both ways: nothing is lost.
- **Differs:**
  - No formatter: a statement that stays in its block keeps its indentation, even a wrong one.
  - Blank lines between fields go by one at a time; IntelliJ asks the code style how many belong there. New braces go on the
    line before, whatever the style.
  - Java: an enum without a `;` after its constants is passed, not entered.
  - An empty last line is no line to move past.
  - Python's `if a: b` on one line is passed; IntelliJ breaks it up to get in.
  - Rust: no rule for a block's last expression: moving a statement below it leaves code that doesn't compile.
- **Missing:** HTML and XML tags, CSS and the other languages (lines move).

#### Unwrap/Remove

- **Works:** ⌘⇧⌦ (Code | Unwrap/Remove…) lists what can go around the caret, from the innermost out. The text shows what
  each would take away and what would stay; what stayed is highlighted until the next key. By the syntax tree in Rust, Go, Java,
  JavaScript, TypeScript, C, C++, C#, PHP, Python and HTML:
  - `if`, loops, `try`, `synchronized`, `unsafe`, `lock` and the like, and plain braces around what is in them.
  - `else`: the branch alone, or without it. `catch` and Python's `elif` can go too.
  - The branch of a `switch` or `match`, with those it falls through to.
  - Lambdas, closures, anonymous classes and Go's `func`, with the call around them.
  - A call around its argument, one operand of an operation, one side of `a ? b : c`, a type around its argument.
  - HTML and JSX tags around what is in them.
  - The start of a `for` and of Go's `if` stays as a statement; one undo; the caret stays with its text.
- **Checked:** 120 of the 126 cases in IntelliJ's Java tests give the same text and caret, the others are about the caret, spacing
  and broken code. The list and the highlights against the reference: the same entries, size and colors. Other languages by examples.
- **Differs:** texts longer than 20 characters are cut in all entries; an `if` without braces gets them for more than one statement.
- **Missing:** several carets (one is left), scripts in HTML, an `else` with nothing after it, other languages' own constructs
  (`match` in Python, `elseif` in PHP).
- **Not checked:** dark, window edges on screen, folded text.

#### Surround With

- **Works:** ⌥⌘T (Code | Surround With…) lists what can go around the selection, or the statement in the caret's line, with what
  each would make of the text beside it (F1 turns that off). A digit or letter chooses. By the syntax tree:
  - Statements in Java, C#, JavaScript, TypeScript, PHP, C, C++, Rust, Go and Python: `if`, `if / else`, loops, `try`, plain
    braces, and the language's own (`synchronized`, `Runnable`, `lock`, `unsafe`, `func() {...}()`, `return`).
  - Expressions: parentheses, a cast, `!(…)`, `instanceof`, a condition around it, a check for null, `Some(…)`, `Ok(…)`, `match`,
    `len(…)`. Which ones by the types the file itself declares; all where it says nothing.
  - JSON: values and properties in an object, an array or quotes.
  - Whole lines between comments that make a region, in every language with comments.
  - A variable that is used after the statements is declared before what goes around them, and gets its value inside.
  - The caret goes to what is to fill in, or Tab goes through it. One undo.
- **Checked:** IntelliJ's own Java, Python and JSON tests: 42 of 70 the same, 20 more but for indentation (IntelliJ reindents with
  its own width) or where a template's caret is; the rest are thrown types and the layout of JSON. All 13 ways around two Java
  samples in the reference: the same text and caret but for what is under Differs. The list with templates, a template's ⋮ and
  its list: the same sizes, places and pixels in light, dark by eye; keys, mouse, Escape, undo.
- **Differs:** the caret's line only looks selected while the list is open, IntelliJ leaves it selected. Several variables of one
  declaration go before it all in the right order. `catch` always takes `Exception`: the thrown types aren't known. Parameters
  don't become `final` for a `Runnable`. A `case` of a `switch` statement gets no `yield`. JSON around it isn't reformatted.
- **Works, live templates:** those that take a selection are at the end of the list, also alone with ⌥⌘J (Surround with Live
  Template…). A template's ⋮ turns it off. See [Live templates](#live-templates).
- **Missing:** several carets (one is left), scripts in HTML, tags, shell, Ruby, Java's try-with-resources.
- **Not checked:** window edges on screen, folded text.

#### Live templates

- **Works:** an abbreviation and Tab put a piece of code there, its variables filled in from the code around it. Tab and ⇧Tab
  go through the variables, Escape ends it.
  - ⌘J lists the templates that apply where the caret is; completion has them after its other suggestions. The list's light bulb
    and ⌥⏎ turn a template off, or the bulb itself.
  - `$SELECTION$` templates go around a selection ([Surround With](#surround-with)). `itar.items` style arguments.
  - IntelliJ's own templates for Java, Python, shell and HTML's elements (Emmet's). Own ones for Rust, Go, JavaScript and
    TypeScript, C, C++ and C#, as `intellij-community` has none for those.
  - Where a template applies (statement, expression, declaration, comment, string, class member) comes from the syntax tree,
    in each language that has one.
  - All of the macros that don't need types: `suggestVariableName`, `suggestIndexName`, `iterableVariable`, `arrayVariable`,
    `className`, `methodName`, `clipboard`, `date`, `camelCase` and so on. Variables of a type are found by the types that the file
    itself declares.
  - Java's full names get an import. Lines are indented by the syntax tree, or as the line around them in Python and shell.
  - Several carets: each gets its own; the carets stay at the first variable, as in IntelliJ.
  - Changes are kept as IntelliJ's XML files in the `templates` folder of the configuration, which are read at the start.
- **Works, Settings | Editor | Live Templates:**
  - The templates by group and subgroup (`Java//tests`), with their check boxes; those that differ from the bundled ones in blue.
  - Add (template or group), remove, duplicate, restore deleted ones; the same by keys. The menu renames and moves to a group,
    changes where several apply at once, restores one's defaults, copies and pastes as XML. Dragging moves to another group.
  - The key that expands all templates, or a custom shortcut, whose link goes to the Keymap page.
  - A template's abbreviation, description, text (colored), key and options, where it applies, and its variables with their
    macros, default values and order.
  - The search goes through collapsed groups and the templates' texts.
  - Edit live template settings (the list's light bulb) opens the page in a dialog with that template; Configure Live Templates…
    in Surround With opens the page.
  - Code | Save as Live Template… makes a template of the selection, which applies where the selection is, in a dialog that leaves
    the editor usable and has an Apply button. Classes that a Java file imports get their full names, and lose them again when
    the template is expanded.
- **Checked** against the reference: 26 Java samples expanded and gone through (22 the same; the others need the JDK, which the
  reference's project lacks), 9 of shell, 1 of HTML, surrounding, several carets. The ⌘J list, its light bulb and the list of
  actions: the same sizes, places and pixels in light. Tab, Enter and Space with and without the list, undo. Rust, Go and Python
  by eye. No delay on a file of 68,000 lines.
- **Checked, the page** against the reference: nothing, one and several selected, a new template, no place where it applies, the custom
  key, both popups, the menu, the dialogs for a group's name, variables and contexts, its own dialog and its error message, the divider: the
  same pixels in light but for the templates' texts and scroll bars; dark for one template. Save as Live Template…: the same place, size and
  pixels in light but for the groups there are.
- **Differs:** a variable that the user has typed in isn't recalculated any more. `psvm` always writes the classic form. Reformatting
  only indents. `iop` and `ior` show for every Java version, IntelliJ has them from Java 25 on. Save as Live Template… leaves names from
  `java.lang`, `import a.*` and the file itself short.
- **Missing:**
  - Java's templates for `main` in classes that need Java 25 (IntelliJ's two subgroups in Java).
  - Emmet's abbreviations (`ul>li*3`); only its single elements expand.
  - Macros that ask the types of a project: `subtypes`, `expectedType` and others give nothing.
  - Scripts inside HTML, JSX's own contexts. XML has its contexts, but no templates of its own.
- **Not checked:** the lists in dark, other than by eye; the page's window edges on screen; Windows' and Linux's keys.

#### Postfix templates

- **Works:** `value.if` and Tab put `if (value) { }` there: a key after an expression puts code around it.
  - Typing the dot lists those that fit, under "Commands" at the end of the suggestions; Enter, Tab or a double click
    expands one. `!` negates.
  - Which fit comes from the expression's type as far as the file itself tells it, and from whether it is a statement of its own.
  - Several expressions end there (`a + b.par`): a list asks which, narrowest first, and shows each in the text.
  - Those that add variables suggest names and types, and Tab goes through them as in a live template. Java and Python get
    the imports they need.
  - IntelliJ's own for Java (43) and Python (30). Own ones for Rust, Go, JavaScript and TypeScript, C, C++ and C#, as
    `intellij-community` has none for those.
  - Rust and Go: the list has the server's own instead when it knows any; Tab expands Jolt's as well.
- **Works, Settings | Editor | General | Postfix Completion:**
  - Turning them off, all or by language or one by one; whether they are in the list, and whether under "Commands"; the key that
    expands them.
  - What the selected one does, with an example before and after, the place blinking.
  - Own ones for every language: key, the types it is for, the whole expression or any part, and the text with `$EXPR$`. Edit,
    duplicate and remove them, by keys too.
  - Another key for a built-in one; Remove gives the old one back. Changed and own ones are in blue.
  - Edit postfix templates settings (the list's light bulb) opens the page in a dialog with that template.
- **Checked** against the reference: 133 Java samples (110 the same, the others are below or need the JDK, which its project
  lacks); which are offered for each type; the list with its header in dark and light and the list of expressions: the same pixels. The
  other languages by eye.
- **Checked, the page** against the reference: nothing, a built-in, a changed and an own one selected, one unchecked, all turned off, the
  balloon, both popups, the dialogs for a new one and for a key, the key's error message, a larger window, its own dialog: the same
  pixels in light but for the examples' colors; dark for the page. Saving and the keys in Jolt only.
- **Differs:**
  - `try` keeps the semicolon that IntelliJ loses.
  - A key right before a semicolon expands too (`n.fori;`), and so does one after a name that isn't declared in the file.
  - An `if` on one line isn't spread over several, as reformatting only indents.
  - `for (;;) s.null` writes the `if`; IntelliJ writes a comparison that doesn't compile.
  - The page: Duplicate says why it doesn't work for every built-in one, where IntelliJ's is gray for some. A built-in's old key
    typed in again is no change. The page's own dialog opens at its full size, with the template selected.
  - Own ones: variables other than `$EXPR$` and `$END$` are places to fill in.
- **Missing:**
  - Own ones in Java: the least language level, static imports, and choosing a class of the project as the type (its name can be
    typed in).
  - `field` in Java. PHP, where a dot joins strings; Ruby and shell.
- **Not checked:** the lists', popups' and dialogs' window edges on screen; dragging the page's dividers.

#### Completing statements

- **Works:** Complete Current Statement (⌘⇧⏎) writes what is missing and puts the caret where the next thing goes, without a
  server. In Rust, Go, Java, JavaScript, TypeScript, C, C++, C#, PHP, JSON and Python:
  - Closes strings and brackets, ends the statement, and adds commas after list entries, fields, `match` arms and arguments
    on lines of their own.
  - Conditions, loops, functions, types, `else`, `case`, lambdas and closures get their parentheses and block. A statement
    after a condition without braces is put in them (Java, C and the like).
  - The caret goes into empty parentheses first, or to the missing part of a `for`.
  - Nothing missing: a new line; after a `return` out of its block. In a comment the next line is one too.
  - JavaScript and TypeScript: semicolons only where the file has them. Rust: none after a block's value.
  - Python: colons, `self`, docstrings.
  - With the suggestions open it chooses the selected one first; its arguments stay to be filled in.
  - Several carets; one undo. Elsewhere it starts a new line.
- **Checked:** with IntelliJ's own test files: 159 of 173 in Java, 82 of 87 in Python and all 5 in JSON give the same text but
  for formatting. In the app against the reference: 56 of 74 cases in Java are the same; the others are below. Every line of 100 source
  files completed whole and with its end cut off: Go comes back the same each time, Java but for 6 of 1,128, Rust but for 251 of 2,380
  (mostly a `;` after a method call that goes on in the next line, or a block's value). The other languages by examples only.
- **Differs:**
  - Works on words and signs instead of the syntax tree, so code that IntelliJ takes apart stays whole: `return a` in a
    `void` method, `a[1`, `if (a && (b || c`, a method without `)` before another one.
  - No formatter: only what is added is indented.
  - `finally`, `else` and `synchronized (a` get their block, which IntelliJ leaves out.
  - `return switch` and `a ? b :` get a `;` too.
  - The number of arguments a method takes isn't known, so missing `)` go to the end.
- **Missing:** the next `@param` in a doc comment, Python's reST docstrings, Ruby, shell, CSS and the other languages.

#### Auto-Indent Lines

- **Works:** ⌃⌥I gives the selected lines, or the caret's, the indentation of what they are in, by the syntax tree (`jolt-syntax`)
  and in the file's own style. The caret goes on to the next line. All languages with colors but YAML. In Markdown text goes to
  its item's or the margin; code, quotes and HTML stay.
- **Checked:** against the reference in Java: 41 cases, the same text and caret. Files with all their indentation taken away
  and given back: 11 of 6,927 lines differ in Rust, 4 of 15,443 in Go, 28 of 2,744 in Java, 55 of 4,481 in TypeScript, 47 of 2,769 in
  TSX, 6 of 6,022 in CSS, 73 of 1,962 in shell. C and C++ differ more (408 of 5,339 and 716 of 3,041), as the samples mix styles.
- **Differs:**
  - Python: only lines in brackets change, as the rest says by its indentation what it belongs to. IntelliJ leaves those too
    when nothing is selected.
  - Text in `<pre>` and lines of strings stay as they are.
  - rustfmt's and gofmt's ways in Rust and Go.
  - Markdown's items stay where they are; IntelliJ moves nested ones to four blanks.
- **Missing:** code style options other than `.editorconfig`'s, languages within others (scripts in HTML), several carets (one is left).

#### Indentation and saving

- **Works:**
  - Tab, Indent and Unindent use the file's own style: its width, and tabs or spaces; at every caret and selection.
  - Saving strips trailing spaces from the lines changed since the last save. Those before the caret stay until it
    has left the line. Undo takes the typing and the stripping back in one step.
  - Font size of one editor or all: Increase, Decrease and Reset (⌃⇧. and ⌃⇧, for all), and ⌘+wheel (Ctrl elsewhere) once
    Settings > Editor > General allows it, which keeps the line under the pointer in place. The gutter grows with it; a
    balloon tells the size, with a link to reset it and a button to the setting.
  - Options on Settings > Editor > General: every line, or none; removing blank lines at the end; ending with a line
    break. Also there: scroll offsets and jumps, minimizing scrolling, and a page of space below the text.
  - Markdown keeps its trailing spaces, as they can be line breaks.
  - A file's indentation is found from its text, but not in plain text files, as in IntelliJ.
- **Checked:** Tab, Indent and Unindent against the reference in Java with 4 spaces, one caret (94 cases); the 10 that
  differ are Indent Selection with nothing selected, which can't be invoked there. Other styles, several carets and
  saving only in Jolt.
- **Checked:** the settings page against the reference, light: only text smoothing differs, and the scheme list's width.
- **Not checked:** scroll jumps against the reference.
- **Differs:** trailing spaces inside a string that goes on over several lines stay, in every language.
- **Missing:**
  - Smart tabs.

#### Smart keys

- **Works:** in every language with colors, from its brackets, strings and comments, without a server:
  - Brackets and quotes come in pairs, are typed over and are deleted together; they surround a selection.
  - Tab goes past a bracket or quote that closed by itself.
  - Enter indents after brackets, `if (a)`, `case 1:`, Python's `:` and inside parentheses, adds a missing `}`,
    continues doc and block comments and splits strings where the language can join them.
  - What isn't finished goes on further in: after `a =`, `a +`, `return`, a dot, `throws`, `extends`, an annotation's arguments.
    Parameters, `for (;;)` and `try (…)` line up below the first one, if IntelliJ's Java does so.
  - Enter in the middle of a line asks the syntax tree where the rest belongs.
  - Enter in HTML, XML and JSX goes by the tags: between `<a>` and `</a>` it opens a line, attributes line up in HTML and XML.
    More on tags [below](#tags).
  - Backspace goes to the line's proper indentation, then joins it to the line before.
  - `}` typed on its own line goes to its block's indentation; `{` and `(` to that of what they belong to.
  - In a Java method `{` stays open until Enter, as it may be for the statements below.
  - End on a blank line goes to its indentation.
  - Word moves, deletions, Extend Selection and double clicks stop at "CamelHumps" if the option is on; the
    "in Different CamelHumps Mode" actions do the opposite.
  - Works at several carets; typing inside a new pair is one undo step.
  - Deletions one after another are undone together, by characters or words. Deleting a line break is a step of its own.
  - The indentation's width, and tabs or spaces, come from the file.
  - All of it can be turned off on the Smart Keys settings page.
  - In plain text brackets, `<>` too, and quotes at a word's start come in pairs, are typed over and are deleted together. Enter
    puts the caret after the blanks before what goes to the next line. Match Brace and Code Block moves count all brackets.
- **Checked:** plain text against the reference: 288 cases of typing, Backspace and block moves, 64 of Enter; all equal.
- **Differs:**
  - No formatter: IntelliJ's lexer rules for C-like languages first, then rules of our own for what isn't finished, for all
    languages. A project's own habits, such as chains at the same depth, aren't known.
  - `case 2:` split from `case 1:` stays at its level, and a lambda's body goes by the lambda's own line; IntelliJ indents
    both oddly. After `= // comment` and an unfinished `List<A,` it doesn't go further in; Jolt does.
  - Blocks made of words, in shell scripts by IntelliJ's rules: Enter goes in after `do`, `then`, `else` and `a)`, and back after
    `;;`. Unlike there, not after `echo then`, also before a comment, and `a) b ;;` stays where it is.
  - Ruby has only a TextMate grammar's rules in IntelliJ; here Enter goes in after what opens a block, also `a { |b|`, but not
    after `if a then b end` or `def a(b) = c`. Typing `end`, `else`, `rescue` or `when` moves the line to where its block starts.
  - JSON (Smart Keys | JSON, all options): Enter adds the comma that is missing and goes on after the value, also from inside it;
    a bracket or quote before another value brings a comma; `:` quotes the name and adds a blank; pasted properties and entries
    get and lose commas, and text pasted into a string is escaped. IntelliJ also breaks `{ x }` into lines there.
  - Another quote typed over one of a string's changes both, and what is escaped between them. In Java the third quote opens a text
    block with its end below, and Enter in the first line keeps to its lines.
  - Braces in HTML's scripts and styles indent; text in `<pre>` stays as it is.
  - `}` under a wrongly indented blank line is put right; IntelliJ leaves it when it can't reformat.
  - Deleting to a word's end or start at `""` takes the two quotes, not the comma beside them.
- **Missing:**
  - Reformat block on `}`, the choices for reformatting on paste, documentation comment stubs, adding carets with a double Option
    (marked on the page).
  - Pasted text only knows the lexer rules.
  - Languages inside others, such as scripts in HTML.
- **Checked:** against the reference, in Java: Enter in 245 places (233 the same; the others are above, or nested array
  braces), End and Backspace on 159 blank lines (309 of 318), `{` in 45 places (all), 246 word moves (none differ), and
  deletions by words. Enter in 50 places in HTML (46).
- **Checked:** Enter at every third line of 46 real files, against how they are written: Rust 99.7 %, Go 97.8 %, JavaScript and
  TypeScript 95.5 %, Java 94.4 %. The misses looked at were mostly a project's own style, or comments the test had joined.
- **Checked:** Enter and typing in JSON in 73 places against the reference: 67 the same, the others are its formatter's lines and the
  indentation in arrays and unfinished texts; IntelliJ's own typing and paste tests. Quotes, text blocks and End at several carets.
- **Checked:** the settings pages, light: only text and check box edges differ. In Jolt with rust-analyzer: together with suggestions, snippets and parameter info,
  keys as the system sends them, three carets, undo.

#### YAML's structure

- **Works:** the keys follow the indentation, as in IntelliJ's YAML plugin, also while the file is incomplete:
  - Enter goes below a key's value or into an empty one, and starts the next `- ` of a list. In an item without anything it
    ends the list.
  - The first `- ` of a list goes to its place below the key. Backspace takes away a `- ` as one.
  - `|` and `>` texts keep their indentation. Brackets and quotes come in pairs only where a value starts.
  - Pasted lines are indented as the place they go to; several lines pasted into a list become items. `one.two` pasted between
    keys becomes a key in a key, or goes to the one there is.
  - Copied lines bring the indentation of the first one along.
  - Move Statement takes a key or an item with all that is in it past the next one, and the comments that stand deeper.
- **Checked:** Enter, `- `, Backspace, End and the pairs against the reference: 728 of 810 cases give the same text and caret, the
  others are below. Move Statement: 146 of 168 moves, up and down. All 70 cases of IntelliJ's paste tests, all 10 of its copy tests.
- **Checked:** in a file of 135,000 lines Enter takes 0.25 s in an unoptimized build, 0.1 s of it for drawing.
- **Differs:**
  - Enter between `[]` or `{}` puts the brackets on lines of their own with one level between, as in other languages. IntelliJ
    leaves the closing one on the caret's line, or indents by what comes before the bracket.
  - Enter before a value (`a: |b`) always puts it below its key, one level deeper. IntelliJ does so only for keys at the margin; others
    end up beside their key, where they mean something else.
  - A `- ` typed below a finished value stays where it is.
  - Below a text over several lines without quotes, a `? ` key or `a: - b`, Enter goes to the key; IntelliJ often one level deeper.
  - Lines that Move Statement takes out of their list keep their indentation. A comment at the top of the file moves too.
  - Text pasted into a `|` or `>` text is indented to it.
  - Smart Keys | YAML turns off that `one.two` becomes keys.
- **Missing:** Auto-Indent Lines, languages inside YAML's texts, quotes added around what is pasted.

#### Markdown's lists, quotes and tables

- **Works:** by a reader of our own for the text's blocks (`markdown_blocks.rs`), so also right after each key:
  - Enter starts the list's next item, with its number and an empty check box; in an empty item it ends the list, or goes to the
    list around it. It goes on with a quote's `>` and with the indentation in code. Between ```` ``` ```` signs it opens a line.
  - ⇧Enter goes on with the item's text on a line of its own.
  - Tab and ⇧Tab move the items at the carets or in the selection in and out, with all that is in them. Lines below an item go to
    its text.
  - Backspace after a marker takes it away as one; in the indentation it goes to that of the item around.
  - Tables: Enter in a cell writes `<br/>`, and a second one breaks the line; ⇧Enter adds a row; Tab and ⇧Tab go through the cells.
  - `(`, `[`, quotes and backticks come in pairs where Markdown lets them; three backticks too. Nothing pairs in code.
  - Pasting an address over a selection makes a link of it. Pasted lines get the signs of the quote or the indentation of the code
    or item they go to.
  - Smart Keys | Markdown: the options, also new numbers for the list after every change, and how items are numbered.
- **Checked:** against the reference: 332 cases of Enter, ⇧Enter, Tab, ⇧Tab, Backspace and typing, 45 with the new numbers on, and
  20 selections with Auto-Indent Lines. But for what is below they are the same. IntelliJ's own tests for pasting and joining.
- **Checked:** the settings page in light and dark, its open list and the box that numbering disables: only text smoothing differs.
- **Checked:** speed in one list of 150,000 lines: a key's own work takes at most 26 ms in an optimized build, new numbers for the
  whole list 61 ms more.
- **Differs:**
  - Items move by the file's own indentation, at least the marker's width; IntelliJ always by four.
  - Enter in code keeps the line's indentation, and in an item's indented code it doesn't start an item.
  - Enter before an indented item keeps the item's place; IntelliJ moves it to the margin.
  - Tab goes through a table's cells in a list too. Backspace between two quotes takes both.
  - In an item with only a rule (`- ***`) Enter keeps the marker. In an empty numbered item right below its parent's text it goes to
    the list around, as elsewhere; IntelliJ takes that line for text.
  - Only `scheme://` and `mailto:` count as an address when pasted, not all that has a colon, such as `std::vec`.
- **Missing:**
  - Tables lined up while typing, links for dropped files and the style of emphasis (marked on the page).
  - Pasting HTML, files and pictures as Markdown.
  - The languages suggested after ```` ``` ````, Enter between HTML tags, Extend Selection by sections.
  - With new numbers on, a line below an item split from `9.` to `10.` isn't counted in the list until the item has text.
- **Not checked:** pasting in the reference itself.

#### Tags

- **Works:** in HTML, XML and JSX, also while the rest isn't finished yet:
  - `>` adds the end tag, unless it is there or the element has none (`<br>`).
  - `</` gets its name and the line the element's indentation; `/` in a tag ends it with `/>` and takes an empty element's end
    tag away.
  - Editing the name in one tag edits the other's, as one undo step.
  - `=` adds quotes after an attribute's name in HTML and XML; a quote typed right after that doesn't add another. `<?` gets
    its `?>` in XML.
  - Brackets and quotes in a page's text stay alone.
  - Double clicks take whole CSS names with their hyphens: in classes and in style sheets.
  - Elements fold, also while a tag is unfinished. Comments and `CDATA` keep their lines on Enter.
  - Settings | Editor | General | Smart Keys | HTML/CSS turns each off.
  - The two tags of the element at the caret are highlighted (`tag_tree.rs`). With elements of the same name in each other, all
    around the caret, each in a color of its own with a line in the gutter. Editor Appearance has its options.
  - The names in both tags, or an attribute's, are highlighted as usages of each other.
- **Differs:**
  - `</` also ends an element inside one that is already ended, and a script; IntelliJ leaves `</`. Right
    before an end tag that fits it stays `</`, where IntelliJ adds a second one in XML.
  - Text in `<pre>` and `CDATA` isn't indented.
- **Missing:**
  - Required attributes and elements when a tag is completed (marked on the page); completion has no tags yet.
  - Entities by name other than the basic ones don't fold; XML's own from its `DOCTYPE` neither.
- **Checked:** against the reference, in HTML and XML each: `>` in 50 places (all), `/` in 40 (36 and 35), `=` in 21 (21 and
  20), quotes in 11, brackets and Backspace in text (all), editing names in 20 places with typing and deleting (all), and
  undoing it (the same texts). Enter in 32 places in XML (30), Auto-Indent in 14 (all). Folding in 13 XML files, 4 of them broken (the same).
  28 mixes of deletions and undo (all). The page, light: only the tree beside it differs. JSX by tests only, as the reference has none.
  Highlighted tags at 52 places in HTML and XML: the same background for each character but where the reference shows warnings
  or misses a script's language; dark in XML (20 of 20); two levels at 0.3 opacity, and none. Text colors in light and dark:
  the same in HTML; in XML Jolt also colors declarations in a `DOCTYPE`.
- **Not checked:** highlighted tags in wrapped and folded lines.

#### Matching brackets

- **Works:** in every language with colors; brackets in strings and comments don't count:
  - The bracket at the caret and its match are highlighted, also with only blanks between it and the caret, and
    the `<>` around types.
  - The indent guide of a highlighted pair, and the one the caret is at, change color; with Current scope on, that of
    the block around the caret too.
  - Match Brace goes to the other bracket, or to the one the caret is inside, for every caret.
  - In HTML, XML and JSX an element's first `<` and last `>` are a pair, as are a value's quotes and the ends of `CDATA`.
  - Move Caret to Code Block Start and End, with and without selection, by `{}` or the indent guide at the caret.
  - A hint above the editor with the opening line, if that is scrolled out of view (see [Hints above the editor](#hints-above-the-editor)).
- **Differs:** a match more than 512K characters from the caret isn't looked for.
- **Missing:**
  - Languages whose blocks are words.
  - In split editors each one shows its pair, not only the active one.
  - Moving to a block's edge isn't a step for Back.
- **Checked:** against the reference, in Java: the three moves from each of 158 places and 7 odd texts (485 of 495
  match; in one invalid text `<>` isn't known to surround types; the others were at indent guides, which the
  reference hadn't made yet). Colors, light: only text smoothing differs, in Java and Python. Dark in Jolt only.
  Match Brace from 52 places in HTML and XML (51; the other is in a script, a language the reference doesn't know).
  At a folded bracket and at 12 ends of wrapped rows: the same, by pixels.
- **Not checked:** block moves along an indent guide and Current scope's guide against the reference (it draws no
  guides without a JDK).

#### Hints above the editor

`editor/fragment_hint.rs` in `jolt-editor`, `jolt-syntax/src/constructs.rs`.

- **Works:** lines that are scrolled out of view, with their numbers, colors, icons and arrows, over the tabs. They aren't wrapped.
  - The declaration or statement that the bracket at the caret closes, 0.3 s after the caret rests; again when its tab is selected.
  - The first line of the indent guide that the caret has come to.
  - The first lines of what the fold arrow under the mouse belongs to, with its comments.
  - Context Info (⌃⇧Q): the function, type or element around the caret, the next one out with each press.
  - As many lines as there is room for above the editor. None for what the sticky lines show.
  - The wheel, the mouse over it, a press, a key, an edit and another tab hide it. That of an indent guide stays while the caret does.
  - What is folded shows below its row, in the same kind of hint.
- **Differs:**
  - The fold arrows in the hint are fully drawn. In IntelliJ they are as faint as they were when the mouse came to the gutter.
  - In Python a fold arrow's lines start at the `def`, in IntelliJ at the body.
- **Checked** against the reference, by pixels: brackets in JSON at 9 places, by content in Java at 9 places (its banners
  move the editor down); indent guides; Context Info in HTML; fold arrows; 16 ways to hide it or not; tabs, splits, the find bar, a
  line wider than the window, wrapped lines, sticky lines, dark. In Jolt only: Rust, Python and a file of 400,000 lines.
- **Not checked:** code lenses above the line.

#### Usages at the caret

`editor/occurrences.rs` in `jolt-editor`; the usages come from language servers.

- **Works:**
  - The usages in the file of what the caret is at, those that write it in another color, with marks in the
    error stripe and the line's text as their tooltip.
  - The other places with the selected text, whatever their case, if there are at most 50. The option for it on the
    Editor Appearance page works.
  - Highlights that touch, from one line to the next, join into one shape. So do find matches.
  - Next and Previous Highlighted Usage (⌃⌥↓, ⌃⌥↑) go through them, and round the file's ends.
  - Highlight Usages in File (⇧⌘F7), and Find Usages in File (⌘F7), which does the same, keep them highlighted while the
    caret moves on, for several things at once. Again on one of them takes its highlights away, Escape all. Find Next and
    Previous then go through them; at the last a hint says so.
  - Highlight Usages with text selected, or on a word in a file without a server, opens the find bar for it. If the bar
    is open already, it looks for both.
- **Missing:**
  - The places a function returns from at `return`, and the loop's ends at `break`, unless the server names them
    (rust-analyzer does).
  - Selected text is looked for with plain options, not those of the last search in a file.
  - Highlight Usages on a `throws`, `return` or `import` for what it stands for, as in Java.
- **Checked:** against the reference, in Java, light and dark: the backgrounds and stripe marks are the same but for
  one edge a device pixel off (the text starts at another part of a pixel); the tooltip's place and size. In Jolt with
  rust-analyzer: moving, typing, selecting.
  Highlight Usages: the colors, marks, hint and steps, in Java, light; in Jolt also with rust-analyzer.
- **Not checked:** folded and wrapped lines, split editors, Highlight Usages in dark themes.

#### Comments

- **Works:** in every language with colors that has comments:
  - Comment with Line Comment comments out the lines of all carets and selections, or uncomments them if all
    are commented; without a selection the caret then goes down a line.
  - Comment with Block Comment wraps the selection, or takes away the comment around the caret.
  - Comments inside a new block comment are split around, or escaped in HTML and XML; a hint says so, or why
    nothing was done.
  - Languages with only one of the two kinds: lines use `/* */` in CSS and `<!-- -->` in HTML; the menu item
    for the other is greyed out.
- **Differs:**
  - Rust and Go get `// ` at the code's indentation, as rustfmt and gofmt keep it. Java and the rest have
    IntelliJ's default, `//` in the first column.
  - Python has no block comments; IntelliJ wraps in `"""`, and can't take it away again.
  - CSS and Markdown follow the general rules; the reference build has no CSS support to compare with.
- **Missing:**
  - The code style options for the first column and the space.
  - Markdown's `[//]: # (…)` form for lines with `-->` in them.
  - The language at the caret, such as a script in HTML: the file's own is used.
  - Folded regions aren't taken as a whole.
- **Checked:** against the reference: 348 cases in Java (one differs, by which end of a selection stays), 158 in HTML
  (none) and 28 in Python (block comments only). Several carets and undo in Jolt.
- **Not checked:** the hint against the reference, and the shortcuts as the system sends them (the screen was
  locked).
- **Not checked:** other languages against the reference; the page in dark; input methods.

#### Multiple carets and column selection

- **Works:**
  - Every caret makes the moves, with and without selecting, each with its own direction and column; carets that meet
    become one.
  - Clone Caret Above and Below: with selections, past lines too short for one, and back in the other direction.
  - Move Line, Duplicate and Delete Line at every caret; Add Carets to Ends of Selected Lines.
  - Escape leaves the first caret.
  - By mouse, with the keymap's shortcuts: Option+drag and middle-button drag select a rectangle, Option+Shift+click adds or
    removes a caret (twice: its word, three times: its line), and dragging on selects with it; Command+Option+Shift+drag adds
    a rectangle; Option+Shift+middle click selects a rectangle up to there. The keys may change during a drag.
  - A middle click goes to the declaration, as the macOS keymap has it.
- **Checked:** against the reference: 858 sequences of actions in three texts; 53 clicks and drags, with tabs, short lines and
    the gutter; the speed of scrolling past the edge; a rectangle's look.
- **Missing:**
  - Sort, Reverse and Unique Lines leave only one caret.
  - Clone Caret Below with a selection over several lines, which grows by a line.
  - Carets in folded text.
  - The middle button pasting the X11 selection on Linux.
- **Differs, not explained:** a selection that ends at a fraction of .6 of a device pixel ends one pixel further left in
  IntelliJ (after 1, 6 or 11 columns of 7.8 points).
- **Not checked:** rectangles over wrapped lines and in column mode.

#### Find and replace

- **Works:**
  - Preserve Case, word by word.
  - Regular expression replacements (`RegExReplacementBuilder`): `$1`, `${name}`, `\n`, `\t`,
    `\x0041`, `\u`, `\l`, `\U`, `\L`, `\E`; a malformed one shows Replace Error.
  - With Regex on, a balloon at the current match with its replacement (`LivePreview`).
  - Exclude and Include. Excluded matches follow edits (`RangeMarkerImpl`).
  - Replace, Replace All and Exclude are disabled without matches.
  - Filter popup (⌃⌥F): search in comments, string literals or outside them; its icon has a green dot.
  - Search In Selection (⌃⌥E, or ⌘R in replace mode); on by itself for Replace over several lines.
    The search follows the selection, and replacing keeps it.
  - The empty search field names the options in use, or the selection.
  - Matches mark the error stripe; excluded ones are struck through.
  - An emptied search goes back to where it started.
  - More popup: Add Selection for Next Occurrence (⌃G), Unselect Occurrence (⌃⇧G), Select All
    Occurrences (⌃⌘G, ⌥Enter), Scroll to Results During Typing.
  - Past the last match a hint says so, and the next step goes on from the other end.
  - From 10,000 matches on only the current one is highlighted; "Click to highlight" shows them all.
    Stepping and Replace All take every match.
  - Empty matches (`^`, `x*`) count and show as a bar; "Vague pattern" for a pattern of nothing but `|`.
  - The replace buttons take the focus from a press or Tab, with its ring; Space presses them.
  - Tab goes through the fields, their options (Match Case, Words, Regex, Preserve Case) and the enabled replace buttons, and round
    again. A focused option has a frame, and Space turns it on or off. A press on one, or on the fields' clear and New Line buttons,
    leaves the focus where it is.
  - Replace All leaves the view where it was.
  - Find Next and Previous (⌘G, ⇧⌘G) with the bar closed: on with its last search in any editor, with
    the hint at the end and round to the other side; they open the bar when nothing was searched.
    After Add Selection for Next Occurrence they look for its text. Next and Previous Occurrence of
    the Word at Caret.
  - Several lines in the fields: the New Line button and ⇧⌘Enter, up to three rows, then a scroll bar;
    a longer line gets one too. Up and Down then move the caret. Find takes a selection of several lines.
  - A match over several lines is outlined as one shape. ⌘Enter goes from the search field to the editor.
  - The link in the Regex option's tooltip (here, in Find in Files and in Search Everywhere) shows the syntax in a popup
    (`RegExHelpPopup`). It stays until Escape, its button, or a middle or Shift click on its title; it can be moved and resized, and
    keeps its place and size for all projects. Its text can be selected and copied, and its link opens in the browser.
- **Checked:** the syntax popup: its size, place over the find bar's button, smallest width and, with the reference's first rows in
  it, every pixel but the letters' edges (Islands Dark). Its keys, selection, wrapping and kept size in Jolt only. The balloon's size and place, the disabled buttons, the filter popup, the frames of
  matches in a selection, the strikeout and the stripe marks (Islands Dark). The More popup on
  screen, with its rim and shadow. The hint above and below: in the frame, not a window. In
  Islands Light, the bar, the matches (their text black), the history list and the More popup. Icons
  overlapping in a narrow bar, as in IntelliJ. Replace in a selection,
  Include, Replace Error and the More popup's actions in Jolt only. The fields' size with one to four
  lines, a long line and in the replace mode. The match limit's link (hovered, clicked), the counts, bad and
  vague patterns, empty matches and the replace buttons' focus ring; a focused option, on and off; the Tab order, the keys in the
  fields and dragging their bars in Jolt only.
  A match that ends where a line wraps, against the reference, light.
- **Missing:**
  - Non-Project Files Protection before editing a file outside the project.
  - Undoing a Replace All forgets the exclusions between its matches.
  - Find Next after a search in the selection searches the whole text.
- **Differs:** regular expressions use Rust's `regex` (lookaround and backreferences differ). The syntax popup describes that one, in
  words of its own.
- **Not checked:** whether Find in Files and Search Everywhere stay open in the reference as the syntax popup opens over them, as they
  do in Jolt.

#### Folding

- **Works:**
  - What can be folded comes from the language servers (all of a file's), and is asked for again after edits. Until they
    answer, and in languages without one, it comes from the syntax tree (`jolt-syntax`), by the rules of IntelliJ's open
    plugins: Java, JSON, YAML, TOML, shell, Markdown, HTML, XML and Python. Others get Java's rules, Ruby its own.
  - The text in place of what is folded says what it is, such as `{ 3 keys }` or a documentation comment's first line.
  - Regions named by comments (`region`, `<editor-fold>`), also in files with a server. Navigate | Custom Folding… (⌥⌘.)
    lists them, those in others further in, to go to one.
  - Arrows in the gutter, fading in while the mouse is over it. A click folds or unfolds, with Option (Alt) also what is inside.
  - Folding inside folding, and all the actions: Expand and Collapse, Recursively, All (in two steps), To Level 1 to 5, Documentation
    Comments, Fold Selection, and the toggle. Fold Code Block folds the block around the caret, and the next one out if
    pressed again, in all languages with braces (Java only in IntelliJ).
  - What is folded shows as the server's text or `...`; a click unfolds it, and hovering it shows its lines.
  - A bottom arrow whose region starts out of view shows the first lines (see [Hints above the editor](#hints-above-the-editor)).
  - Imports, file headers and some of Markdown and HTML are folded in a newly opened file. Settings | Editor | General |
    Code Folding says what, and has the arrows' options.
  - What is folded or unfolded by hand stays so when the file is opened again, also if it was changed elsewhere, as far as the
    line a region starts on is still there once.
  - Fold Selection keeps the selection, and the caret's row at its height.
  - A caret that gets hidden comes back to its place when unfolded. Moving or searching into folded text unfolds it.
  - Folded text with an error, a warning, a usage or something searched for shows that on its placeholder.
  - Each side of a split folds on its own.
- **Missing:**
  - Java's one-line methods, closures, generic parameters and I18n strings; Markdown's table of contents and `<details>`;
    HTML entities by name other than the basic ones. The Java and JSON groups on the settings page.
- **Differs:**
  - Left and Right step over folded text at once. In IntelliJ the caret goes through each character of the placeholder, and a press
    inside it shows the caret there.
  - A folded region stays folded when an edit moves only one of its ends, where IntelliJ unfolds it.
  - Both kinds of region comments work in one file. IntelliJ knows only the kind it meets first. It also misses some block
    comments before a member.
  - After Fold Selection the caret is before the placeholder. IntelliJ shows it there too, but has it in the folded text, so that
    typing after Escape goes there.
  - After a change elsewhere, IntelliJ finds methods again by their names and other regions by their place in the file.
  - Back returns from Custom Folding… to where the caret was. IntelliJ goes back to an older place, as it doesn't note this jump.
  - A YAML file's first comments fold on their own, not with the first document. Styles and scripts in HTML fold inside too.
- **Checked:**
  - What can be folded, and as what, in sample files of the seven languages the reference knows: the same but for the above.
  - 120,000 regions in a 2.5 MB JSON file: no delay when moving and typing.
  - 1,000 random runs of the actions and caret moves against the reference: 1 differs, by the column kept when moving up
    from a placeholder. Left and Right were left out.
  - Fold Code Block from 78 places in Java, three times each: the same regions and caret as the reference.
  - Custom Folding… against the reference, light: three lists' sizes, places and pixels, the keys, where it leads and how far it
    scrolls, and the hint in a file without regions.
  - Arrows, placeholders, the hover popup and the settings page against the reference, light. Only text smoothing differs.
  - Rust, Go and Python servers, typing beside folds, undo, split, wrapped lines, dark drawing.
  - Dark: arrows and placeholders, folded and open, with and without the mouse over the gutter. Only text smoothing differs.
- **Not checked:** the hover popup in dark; several carets in folded text; folding in very large files with
  wrapped lines.

#### Soft wraps

- **Works:**
  - Lines wrap at spaces, else before or after a sign, else anywhere; toggled for one editor from its gutter menu.
  - Markdown, `.txt`, `.rst` and `.adoc` files open wrapped; the names are an option.
  - Wrapped rows start at their line's indentation, and more if set. The signs show on the caret's line only, or on all.
  - An edit wraps only the rows it changes, also in a line of many megabytes.
  - A text with a line of over 100,000 characters ([Advanced Settings](#advanced-settings-page)) is wrapped by force, when it opens and as
    it changes, with a banner that says so and can be hidden for the editor or for good. Once unwrapped, it stays so. In a comparison
    both sides are wrapped, and the option isn't changed by it.
  - The first visible row stays the first when the width changes, and when wrapping is switched on or off.
  - A line whose first row is above the view keeps its number at the view's top.
  - End goes to the row's end, then the line's; Home to the row's text, the start of its indentation, then the line's text.
    The caret can stand at a row's end, or in the space around a wrap, as when moving up and down.
  - Rows break by the characters' widths (`char_widths.rs`): Chinese, Japanese, emoji, names of invisible characters, hints.
- **Checked:** where rows break and start against the reference, in a `.txt` file; indented lists; Japanese text, emoji and tabs
    after them, names of invisible characters; 754 moves in wrapped lines (3 differed,
    by Extend Selection's caret, which stays now), clicks and drags; the signs' places; switching wrapping on and off, light. A line of
    120,000 characters with its banner in both themes: the rows, hiding the banner, unwrapping and wrapping again; the options of a
    comparison with such a line. 240,000 random edits give the rows that wrapping everything again does.
    In Jolt a file with a single line of 20 MB opens in under a second, and keys take as long in it as in a short one, but for Extend
    Selection (0.2 s at 2 MB, up to 3 s at 20 MB).
- **Differs:** files over 2.5 MB don't wrap by themselves. The sign at a row's end can be one point off where the row ends on a
  whole pixel: IntelliJ's sums of character widths fall just below it there.
- **Checked:** wraps after a folded part of a row, in the Git window's console.
- **Missing:** languages' own places to wrap (`LineWrapPositionStrategy` of Markdown, Java, JSON, Python and XML).
  Showing whitespace in wrapped rows marks their indentation too; an edit in wrapped lines in a split
  editor wraps the whole text again. Bold text in a font that isn't monospaced counts as wide as plain text.
- **Not checked:** a font that isn't monospaced; where completion and other popups open in lines with wide characters.

#### Invisible characters

- **Works** (`special_characters.rs`, from `SpecialCharacterFragment`):
  - Control codes, no-break and other special spaces, joiners, direction marks and the byte order mark show by their names in
    brackets, such as `NBSP`, in the text's color and the plain font.
  - Joiners between letters or emoji, and spaces before a combining mark, stay as they are.
  - The caret goes past a name in one step; a click goes to the nearer side; the block caret covers all of it.
  - Tabs end at the same stops whatever is before them: names, wide characters or hints.
- **Checked:** all kinds of names, brackets beside each other, tabs after names, Chinese and accents
  against the reference, in both themes, also with spaces shown and selected; colored and italic code in light; clicks at 120 places with the bar and at 321 with the block caret; selections; wrapped lines.
- **Differs:** Java draws emoji smaller, and an accent over a wide space elsewhere. Kana beside each other are kerned by the system,
  up to 0.8 points a pair, IntelliJ's aren't.
- **Missing:**
  - Text that runs from right to left isn't laid out so, and there is no banner about it.
- **Not checked:** letter spacing, comparisons, lines too long to lay out at once.

#### Inlay hints

The language servers' hints, such as `: usize` after a name or `radius:` before an argument
(`inlay_hints.rs` in `jolt-lsp`, `jolt-editor` and `jolt-workbench`).

- **Works:**
  - Hints of all the file's servers. They follow edits until the server answers again, and are shown in every
    split and in wrapped lines.
  - A hint is one stop for Left and Right, and typing goes before or after it, depending on the caret's
    side. A click puts the caret on the nearer side.
  - ⌘ over a part that leads somewhere shows it as a link; ⌘-click opens it, such as a type's declaration.
  - A server's tooltip for a hint or a part of it.
  - Toggle Inlay Hints Globally, from Find Action.
  - gopls sends none unless asked. Jolt asks for parameter names, type arguments and the values of constants, not
    for the types of variables or fields.
  - A square with the color before colors in CSS, HTML's styles and what else a server finds (`textDocument/documentColor`).
    Pointing at it tells the color in two ways.
- **Missing:**
  - Choosing kinds of hints per language, and the menu on a hint. The Inlay Hints settings page has only code lenses,
    as IntelliJ's has for language servers.
  - With several carets, or with a selection, a caret has no side of a hint.
  - Hints in column selection mode and in very long lines.
  - Choosing another color by clicking its square, which IntelliJ doesn't have for language servers either.
- **Differs:** tooltips show in the documentation popup, not in a hint balloon.
- **Checked:** boxes, text places and the text after them against the reference, light: only the smoothing of the
  letters differs. The color squares and their balloon, dark.
- **Not checked:** dark, hovered links and the places where lines wrap against the reference; tooltips in the app, as
  none of the servers sent any.

#### Code lenses

What the language servers tell about a declaration, in a row of its own above it, such as `3 implementations`
(`code_lens.rs` in `jolt-lsp`, `jolt-editor` and `jolt-workbench`). IntelliJ calls this Code Vision.

- **Works:**
  - Lenses of all the file's servers. They follow edits until the server answers again, and are shown in every split,
    in wrapped lines and beside folded text. The text in view stays in place when rows come or go.
  - A click runs the lens: it goes to the place, lists several at the mouse, or runs the server's command.
  - The caret and the line numbers skip the rows, and a press on one leaves the caret alone.
  - Right-click: hide the servers' lenses or all of them, or open the settings.
  - Editor | Inlay Hints: turning them on and off, and how many a row may have.
  - rust-analyzer: implementations. gopls: its commands in `go.mod`, `go generate` and others.
- **Missing:**
  - Running, testing and debugging from a lens, which needs run configurations. rust-analyzer isn't asked for them.
  - rust-analyzer's counts of references, which it leaves off unless its settings ask for them.
  - Icons in lenses, the position to the right of a line (its settings are marked as unported), and More… when there are
    more in a row than the settings allow.
  - The rows are hidden in column selection mode.
- **Differs:** a lens in a later row of a wrapped line shows above the line's first row.
- **Checked:** against the reference, light and dark, with the same lenses in both: places, looks, hovering, selections,
  the menu, clicks on and beside them, Up and Down, Enter and undo. Only the smoothing of the letters differs. With
  rust-analyzer and gopls: showing, clicking, hiding.
- **Not checked:** Page Up and Page Down, as the reference's editor was lower; the menu's window on the screen.

#### Indent guides, whitespace and sticky lines

- **Works:**
  - Indent guides (`editor/indent_guides.rs`): the caret's is highlighted. They start below the first row of a wrapped line, go
    around wrapped rows that start left of them, and are gone with what is folded. Drawing in a block of 210,000 lines takes 0.1 s
    in an unoptimized build.
  - Sticky lines (`editor/sticky_lines.rs`, `jolt-syntax/src/scopes.rs`): the first lines of the declarations and blocks around the
    top of the view stay there, five at most, with their numbers, colors, selection and guides. On by default, as in IntelliJ.
    - A click goes to the line, a middle click too; the wheel scrolls through them. The caret isn't scrolled under them, and Page Up
      and Page Down leave them out.
    - Their menu: Configure Sticky Lines…, Disable for the language, Disable. Over the line numbers it is the gutter's menu.
    - Editor > General > Sticky Lines: on or off, how many, in which languages, and a link to their colors.
    - In C, C#, C++, CSS, Go, HTML, Java, JavaScript, JSON, PHP, Python, Ruby, Rust, TypeScript, XML and YAML.
  - White space (`editor/whitespaces.rs`): dots for spaces, lines for tabs and boxes for ideographic spaces, which grow with the font.
    Each of the regions before, in and after the text and the selected ones is shown or not.
- **Checked** against the reference, by pixels: JSON, XML, YAML and HTML at 30 scroll places, and Java by eye; hovering, clicks,
  selections, the guides of the caret and of braces, keys and the wheel; folded and wrapped lines, scrolled sideways; nine levels;
  five window sizes; splits; the dark theme; the menu, the notification and the settings page with its link.
- **Differs:**
  - The languages IntelliJ's community edition lacks go by its rules for Java. CSS rules stick, for which the reference has no support.
  - Markdown isn't among the page's languages: IntelliJ lists it, but nothing of it sticks.
  - A space's dot whose middle is at a pixel's edge can be a device pixel beside IntelliJ's, which sums the widths up otherwise.
- **Checked** for white space, by pixels, in both themes: at 13, 17 and 20 points, selected, in wrapped lines and beside folded text.
- **Missing:**
  - The picture of a dragged tab has no sticky lines.
- **Not checked:** the order in which Find Action lists their actions; the menu's window edges on screen.

#### Breadcrumbs of the editor

`breadcrumbs_panel.rs` in `jolt-editor`, `jolt-syntax/src/crumbs.rs`.

- **Works:**
  - A bar below the editor, or above it, with the declarations, keys, elements or headings that the caret is in. It follows 0.2 s
    after the caret and the text rest, also in unsaved text.
  - Hovering, with the element's start and end tag as the tooltip in HTML and XML and a longer text in Python. A click goes to the
    name, with Shift or ⌘ selecting all of it. A swipe sideways scrolls a bar that is too long.
  - Nested elements with the same tag have their crumbs in the colors of the tags around the caret.
  - A crumb's menu in JSON (Copy qualified name, Copy JSON pointer) and YAML (Copy key); elsewhere it is the gutter's menu.
  - View > Active Editor > Show Breadcrumbs for the one editor; Appearance > Breadcrumbs > Top, Bottom and Don't Show in the gutter's
    menu; all four in Find Action. Distraction-free mode hides them.
  - Editor > General > Breadcrumbs: on or off, where, in which languages, and a link to their colors.
  - In comparisons, for each side, by their own option in the gutter's menu and the settings popup.
  - In C, C#, C++, CSS, Go, HTML, Java, JavaScript, JSON, Markdown, PHP, Python, Ruby, Rust, TypeScript, XML and YAML.
  - On in no language at first, as in IntelliJ: JSON, XML, HTML, YAML, Python and Markdown are off, and the others while the navigation
    bar shows members.
- **Checked** against the reference:
  - The crumbs of JSON, XML, HTML, YAML, Markdown and Java at every place in 17 files (130,000 places): no differences.
  - By pixels: the bar at the bottom and at the top, hovered, pressed, after moves of the caret, with colors, too long for the window,
    over the find bar, in the dark theme; the tooltips and menus; the page; both sides of a comparison.
- **Differs:**
  - They come from the syntax tree in every language, also in those where IntelliJ asks a language server.
  - Top and Bottom show them at once in a language that is off. IntelliJ then shows nothing until some setting changes again.
  - A bar that is moved to the top over a banner looks as it does after opening the file again.
  - Copying the name of a value in an array inside an array: IntelliJ repeats the inner index for the outer one.
- **Missing:** Java's tooltips (what kind of member it is, with its types).
- **Not checked:** the menus' places with the bar at the bottom, as the screen was asleep; swiping sideways; the bar over a banner;
  other sizes of the interface's font.

#### Clipboard history

`content_chooser.rs` in `jolt-workbench`, a port of `ContentChooser`.

- **Works:** Paste from History (⇧⌘V): the earlier copies with a preview of the selected one in an editor.
  - Typing filters them. 1 to 9 and 0 paste one, Enter or a double click the selected ones, several joined by line breaks.
  - Delete or Backspace forgets one. A pasted one becomes the newest copy. Paste as Plain Text.
  - The divider, the dialog's place and its size are remembered.
- **Checked** against the reference: 40 states in dark, light and compact, from 371×137 to 700×640: filtering, all keys, clicks and
  drags in the list, deleting, the wheel, the divider, the preview with the focus. The same pixels but for the letters' smoothing.
- **Differs:** Paste as Plain Text with nothing selected does nothing; IntelliJ replaces the selection with an empty text.
- **Missing:** pasting from it into text fields and the commit message.
- **Not checked:** Paste as Plain Text with its button; dragging the sideways scroll bar.

#### Extend Selection

- **Works:**
  - In code: hump, word, then each larger part of the syntax tree, whole lines where a part has them for itself.
    - Strings and lists without their brackets, calls with their names, ends of qualified names.
    - Statements up to blank lines, `if` with and without `else`, `for` headers, cases with their labels.
    - Declarations with their comments and attributes, then with the blank lines after them.
  - In HTML and XML: lines of text, all of an element's content, its tags, the element; class names with their hyphens.
  - In prose and comments: what is in quotes or brackets, sentences, paragraphs.
  - White space around the caret, unless turned off in Advanced Settings; several carets; Shrink Selection goes the same way back. The caret stays where it is.
- **Checked:** against the reference, step by step from about 180 places in Java and every place in 72 plain texts; shrinking in 189
  cases, but for a doc comment's `/**`; 56 sequences in HTML and XML (2 differ: file paths, below).
- **Missing:**
  - `int x, y;` as one field and a comment after a block on its line (IntelliJ's Java parser has them so).
  - Tags and signs in doc comments; the lines of an indent guide from white space beside it.
  - The parts of a file path in an attribute, such as `src`.
- **Differs:** in JSON, Jolt also selects what is inside brackets, without them.
- **Not checked:** languages that the reference doesn't know; their steps come from the same rules.

#### Editor tabs and splits

- **Works:**
  - The tab menu; IntelliJ's tab options in Settings, all of them.
  - The ⋮ button's menu: recent files and places, Go to File, closing, reopening, bookmarking the open tabs, splits, the settings.
  - Reopen Closed Tab opens the tabs closed in that split, the last one first, where they were.
  - Tabs, the frame's title and detached windows' titles show the folders that differ for open files
    of the same name (`UniqueNameEditorTabTitleProvider`), unless turned off.
  - Tabs above, below, left or right of the editor, or none; a column at a side is as wide as its widest tab and gets
    narrower by dragging its edge (75 at least), which each group remembers.
  - Tabs that don't fit scroll with the wheel or the thin bar over them, and go back to the selected one 2 s after the
    pointer left. Those cut off fade out; a hovered or pinned one in a column keeps its button and fades its name.
  - Instead of scrolling, they can shrink, or go on in further rows; pinned ones can have a row of their own.
  - The arrow button and Window | Editor Tabs | Show Hidden Tabs list the hidden ones, with their close and pin buttons.
  - Each group has an order of its own, and a file is pinned in each on its own.
  - Pinned tabs come first. Unpinning by the pin; ⌥-click on the close button closes the others.
  - Dragging a tab along its row or column: the others make room for it as it goes. Dragged out, it goes to any place in a
    row, to another group, to a side of an editor, which splits it, or into a window of its own; a label or a shaded area shows
    where. Escape cancels it, and so does releasing ⌥ where only ⌥ may drag.
  - Tabs sorted by name, until one is dragged: a notification offers to sort them again, or always. Opening new ones at the end.
  - A closed tab passes the selection to the one before it, the one after it, or the one used last, as chosen in Settings. Over the tab
    limit the ones used least go first, or the unchanged ones; a lower limit applies at once.
  - The dot on tabs with unsaved changes and the tooltips can be turned off.
  - The divider between groups sits on whole pixels and stops at the groups' least sizes.
  - Going round the splits (⌥⇥, ⌥⇧⇥), stretching one to a side, and Maximize Editor / Normalize Splits, which moves the dividers
    over 350 ms.
  - Select Next, Previous and Last Tab and Select Tab #1 to #9. In an active tool window they step through its tabs, or the Project
    window's views.
  - A double click on a tab or beside the tabs hides the tool windows and brings them back; on a preview tab it makes it stay.
    [Advanced Settings](#advanced-settings-page) can turn that off, or have it maximize the split.
    A middle or ⇧-click closes the tab where the button is released, ⌥⇧-click the others; ⌘-click lists the file's folders.
  - The Editor Tabs menu while a tool window is active: closing works on all splits then, and the focus stays.
  - Tooltips: the file's path, with "Preview Tab" before it; what its icon stands for over that; the button's.
  - Close All Tabs also closes pinned ones; the other close actions keep them. Their texts in splits and for a column.
  - A file opens again as it was left: its carets and what they select, what is folded, and the caret's row where it was in the
    view. The last 50 closed ones do, also after a restart.
  - A caret that the editor gets too short to show, as by a split or a tool window below, is scrolled back into view.
- **Checked** against the reference: rows and columns at each side, scrolled, hovered, cut off, pinned, split, with the
  button right, left and hidden, without icons, light and compact; the hidden tabs' list; tooltips; the tab menu's entries;
  the ⋮ menu with and without splits and closed tabs; closing and reopening in splits; the order after pinning and unsplitting;
  the order and the pins in each group after opening, pinning, closing, reopening, moving and joining (15 steps);
  dragging along, out, between groups and into splits, with the tabs at each side,
  pinned, cut off and scrolled, in light and dark; the divider at every step. In Jolt only: ⌥-click, the names' settings row,
  detached windows, tooltips hiding on a press or a drag, and the new group taking the focus.
  - The options: 4 to 28 tabs that shrink, in up to 11 rows and with a pinned row, above, below and beside the editor, hovered, in
    narrow frames, with splits, in light and dark; dragging within and between rows; the wheel and the bar over two rows; the order
    while sorted, after dragging and after sorting ends; what is selected after closing; both limits; the Settings page in every state.
  - Stretching, maximizing and normalizing two, three and nested splits; the Editor Tabs menu in each, and from a tool window; tabs clicked
    once to four times, with ⇧, ⌥, ⌘ and the middle button, released elsewhere; preview tabs; the close button clicked twice;
    tab steps in the Project and Problems windows. In light.
  - Opening again: 8 cases with folds, selections, several carets and partly scrolled rows, and splits with the caret at three
    heights: the same carets, folds and rows. A tool window opening below the caret and closing. In Jolt only: restarts, files changed elsewhere, opening at a line.
- **Not checked:**
  - On screen, as the screen was locked: the list's edges and the image of a dragged tab. The editor's scroll bar was
    darker in the reference at times then, for no known reason.
  - Tabs with a file color, themes without islands, Linux and Windows.
  - Several rows in detached windows, and dragging tabs between rows below the editor and another group.
  - Opening again: preview tabs, wrapped lines, files with a server.
  - Where ⌥⇥ goes: ported from the source only, as the reference doesn't move the focus while in the background. Tab steps in Find and
    Hierarchy.
- **Differs:**
  - A preview tab that shows in several groups is one in all of them.
  - Tabs with unsaved changes have their dot unless turned off; IntelliJ shows none unless turned on.
  - A sorted tab dropped back on its own place: IntelliJ shows the tabs unsorted until something lays them out again.
  - Unsplitting beyond the tab limit closes the least recently used tabs; IntelliJ leaves out those added last.
  - Opening a file that is open in a detached window goes to that window; IntelliJ opens it in the active group too, except from
    the Switcher, navigation and comparisons.
  - The tooltip over a read-only file's icon has fewer lines.
  - After maximizing, an editor whose caret went out of view while it shrank can be scrolled up to a line apart: in both it depends on
    how many steps the movement had.
- **Missing:**
  - A detached window's tab can only go back as a whole: not to a place or side of a group, nor into another window.
  - Splitting a comparison's tab. In its menu and a log's: Show Diff in Separate Window.
  - The buttons for editor and preview beside a Markdown file's tabs.
  - Detached windows hold a single tab: no dropping other tabs in, no splits; only closing, saving,
    encoding, pinning, bookmarks, Go to Line and Copy Reference are handled there. Its ⋮ menu's recent files and Go to File don't.

#### Encodings and line separators

- **Works:**
  - Files in 75 encodings, all common ones among them. Which one is found as in IntelliJ: by a byte order mark, by what the text
    says (XML, HTML, Python), by its bytes, then by what is chosen for the file, its folder, the project or all projects.
  - The status bar's widget and File | File Encoding: a popup with the usual encodings and all of them, warnings on those that would
    lose something, and the question whether to reload the file or convert it.
  - Undo and Redo of these, after a question; adding and removing byte order marks.
  - A banner over files read in a wrong encoding, and over those in another than `.editorconfig` asks for, with their fixes.
  - Warnings on characters that the file's encoding lacks, with the fix to change it.
  - Settings | Editor | File Encodings: the encodings for all projects, the project, files, folders and properties files, and
    whether new files get a byte order mark. A project's choices in `.idea/encodings.xml` are taken the first time.
  - New files, and Git's versions of files in comparisons, annotations and the gutter, are in the encoding chosen for them.
- **Checked** against the reference, in light: detection (21 files); the popup's entries and warnings from the widget, the menu,
  the banner, a fix and the settings page; reloading, converting, the five questions, undo and redo with theirs; byte order
  marks; the banners; the warnings with their tooltip, bulb and list. The settings page: its buttons, their popups, the table
  sorted by both columns both ways, one and several rows selected by click and key, removing, searching, editing paths, a
  file's, a folder's and a refused file's encoding, the list for byte order marks. Where the questions open.
- **Not checked:**
  - In dark, and the popups' and dialogs' edges on screen. Linux and Windows.
  - Read-only and renamed files; Ignore in `.editorconfig`'s banner; staged and annotated files in other encodings, but by tests.
- **Differs:**
  - Applying `.editorconfig`'s encoding asks before it loses characters; IntelliJ writes "?" for them without a word.
  - After a conversion that lost characters, a second Undo brings them back.
  - Reload asks what to do with unsaved changes; IntelliJ does nothing then, and doesn't say so.
  - A file of unknown type that isn't in UTF-8 opens as text, with the banner; IntelliJ asks for its type.
  - A file with mixed line ends keeps them, each line its own, also in the editor and in commits of some lines; new lines end with LF.
  - OK on the settings page closes the dialog before the questions about single files; IntelliJ asks them over it.
  - Escape while searching or editing in the page's table ends only that; IntelliJ closes the settings and forgets the changes.
- **Missing:**
  - The other 98 of Java's 173 encodings: most of IBM's code pages, variants of Big5, EUC and Shift JIS, ISO-2022 for Chinese and
    Korean, a few of the old Mac's, CESU-8.
  - Transparent native-to-ascii conversion of properties files.
  - What the banner's gear offers, and the options beside the fixes in the context actions: they are an inspection's, and Jolt has no
    settings for inspections.
  - The problem of a wrong encoding in the Problems tool window.
  - Copied files don't take `.editorconfig`'s encoding.
  - The settings page looks at files as they are on the disk, not at unsaved texts.

#### EditorConfig and indents

- **Works:**
  - `.editorconfig` files from the file's folder up to `root = true`: `indent_style`, `indent_size`, `tab_width`,
    `end_of_line`, `charset`, `trim_trailing_whitespace`, `insert_final_newline` and `max_line_length`. Also
    `ij_continuation_indent_size`, and these for one language (`ij_java_indent_size`).
  - They set what Enter, Tab, Indent, Auto-Indent and pasting write, how wide tabs show, where the right margin is, what
    saving cleans up, and what servers are asked to reformat to. Line breaks and charset count for new files only.
  - Open editors follow a file that is changed, added or removed, by Jolt or another program.
  - The widget's popup: opening the files, switching EditorConfig or the detection of indents off and on for the project,
    keeping the usual indents in a file, and Reindent File.
  - A banner over `.editorconfig` files while the project doesn't use them.
- **Checked** against the reference: what Enter and Tab write (16 configurations, 80 cases), the saved bytes (18 cases),
  the widget, its tooltip, every popup and the banner, in light; the widget, tooltip, two popups and the banner in dark.
- **Differs:**
  - What the files say nothing about is still detected from the text. IntelliJ stops detecting as soon as one applies.
  - `charset` counts for every empty file, not only for those made in the IDE.
  - `ij_indent_size` and `ij_any_indent_size` also count with `indent_style = tab`.
- **Not checked:** the popups' edges on screen, detached windows, Linux and Windows.
- **Missing:**
  - Configure Indents and Open Settings: the Code Style page is empty.
  - Completion, checks and colors in `.editorconfig` files; the New EditorConfig File dialog; the preview beside one.
  - IntelliJ's other `ij_` options: formatting is the servers' work. Visual guides, smart tabs and formatter tags could count.
  - `latin1`, as Jolt can't read it. The banner about a file in another charset than it should have.

#### Saving and recovery

- **Works:**
  - Saving as `FileDocumentManagerImpl`: refresh before save; changed files reload, or with unsaved
    changes queue `ConflictResolverDialog` (Load, Keep, Show Difference), which vetoes saves until
    answered; a deleted file's editors close.
  - Synchronize saves first.
  - What other programs change shows at once, also while Jolt is in the background
    (`disk_changes.rs` in `jolt-worker`): open files, the Project view, the changes, and the branch.
  - A reload keeps the editor's place and history: carets stay on their lines, and Undo brings the
    text before it back.
    Undoing it asks first.
  - Files are saved when the application loses the focus, and read again when it gets it; not when one of Jolt's own windows
    takes it, nor while a modal dialog is open.
  - A file is saved at once when its first difference from Git's version appears or its last one goes.
  - Undo that would change another file than the one in use asks first. Where a save removed spaces at line ends there, it
    says that it can't.
  - Save errors show the Cannot Save Files dialog.
- **Checked on screen:** the conflict dialog.
- **Checked** (in Jolt only): files, folders and branches changed from a terminal; Undo after a reload; saving on focus loss with and
  without a dialog open.
- **Not checked:** Redo after a save, against the reference.
- **Missing:**
  - Only the project's folder and its Git folder are watched, wherever that is: other open files, Scratches and a submodule's Git
    folder elsewhere are read again when Jolt is activated.
  - The Log tool window isn't told of what is staged, only of branches and commits.
  - Show Difference's dialog is narrower than IntelliJ's (not sized to its viewers); its viewer is
    unchecked.
  - The Cannot Save Files dialog is unchecked (IntelliJ's async writes never reach it, see
    fork-candidates).
- **Differs:**
  - The recovery journal is Jolt's own; a recovered document is saved only explicitly.
  - Error texts are Rust's.
  - IntelliJ looks for changes when its window is activated and every 15 seconds while nobody uses it;
    Jolt shows them as the system reports them.

#### Write-protected files

- **Works:**
  - Changing a write-protected file opens the "Clear Read-Only Status" dialog. OK makes the file writable and then makes the change;
    Cancel drops it, and a hint says so where IntelliJ shows one.
  - Asked by: typing, the editor's actions, pasting, drops, completion, input methods, Replace in the find bar, refactorings, quick
    fixes, reformatting, and what a language server changes.
  - Changes of several files ask once for all of them: Replace in Files, servers' changes, undoing either.
  - "Do not show this dialog in the future" (per project): files are then made writable without a question.
  - Files that can't be made writable are named in an error, and the dialog stays with them.
  - Text dragged out of a protected file or a viewer is copied, not moved.
  - Typing in a viewer (a comparison's old side) shows "This view is read-only".
- **Checked** against the reference: the dialog with one file, with 12 and with a path too long for it, a selected and a hovered row,
  larger and smallest, light and dark; the error; both hints. In Jolt only: what follows each answer, for typing, Enter, completion,
  drops, the find bar, Replace in Files, a server's change, and undo.
- **Differs:** the files are in the order of the changes; IntelliJ's has none.
- **Missing:**
  - Where to turn the dialog on again: IntelliJ has it on the Version Control page.
  - "Using version control integration" is always disabled, as with Git in IntelliJ.
  - Moving and deleting protected files doesn't ask.
- **Not checked:** on screen (it was locked), Linux and Windows.

#### Scratch files

- **Works:**
  - The Scratches pane; the badge on scratch files' icons; "Scratches" as the navigation bar's first item.
  - New Scratch File (⇧⌘N): the language popup with the last four used, plain text and "From selection", search by name or
    extension. The file goes next to the current one if that is a scratch file, and undoing asks first.
  - New Scratch Buffer (`buffer1.txt` to `buffer5.txt` in turn), only through Find Action or a shortcut of one's own.
  - Change Language in the editor's, tabs' and Project view's menus, with undo.
  - Show Scratch Files: the Recent Locations popup over them, with Show edited only and Delete.
  - "Create new scratch file from selection" in Show Context Actions.
- **Missing:**
  - Export to Scratch File (a list's, tree's or console's text).
  - The language at the caret where one is embedded in another; "From selection" takes the file's.
  - List popups selecting the entry chosen most often for the typed text (`autoSelectUsingStatistics`).
- **Differs:**
  - A scratch file's language is always its extension's. IntelliJ keeps a language per file, and renames only files whose
    extension matched the old one.
  - The languages listed are those Jolt knows, so the popup is narrower.
- **Checked:** popup (opened, searching, nothing found, with a selection), badge, navigation bar, menus' entries and Show
  Scratch Files against the reference; the popup in the dark theme too.
- **Not checked:** the popup's edges on screen, the error for a file that can't be created, creating one from the selection in
  Show Context Actions, New Scratch Buffer over a buffer that exists, Windows and Linux.

#### Editor context menu

- **Works:** the Git submenu acts on the editor's file as the Project view's does.
- **Missing:** Generate opens an empty popup; Show Context Actions offers only scratch from
  selection; Local History has every item disabled.

#### Gutter menu

- **Works:** Annotate, the bookmark entries, Soft-Wrap, the Appearance toggles, the place of the breadcrumbs.
- **Missing:** Configure Soft Wraps and Gutter Icons settings are disabled; no breakpoint items (no debugger).

#### Editor settings

- **Works:**
  - The caret (`editor/caret_animation.rs`): it glides to its place, snappy or gliding, and fades in and out as it blinks; or both
    at once. A bar, or a block with the text under it in black or white; as high as the text or the line.
  - Method separators (`editor/separators.rs`, `jolt-syntax/src/separators.rs`): a line above each method, class or function
    longer than a line, above its comment; not over folded text, and up to the right margin.
  - End selection and highlighting at the end of the text: on, a selected line break is as wide as an M; off, it reaches the
    editor's side. Until chosen, on in the Islands themes only.
  - The mouse is an arrow over the selection, also right of a selected line's end.
  - Letter spacing (`letter_spacing.rs`), more or less: each letter is in the middle of its cell, a ligature in the middle of
    all of its cells. Color schemes have one of their own (`LETTER_SPACING`).
  - The bold weight chosen on the Font page.
  - The caret past a line's end and inside tabs (`editor/caret_moves.rs`), each if its option on Editor > General is on: by keys,
    clicks, drags and Clone Caret. What is typed, pasted or completed there gets the missing spaces before it.
  - A click with the block caret on goes to the character under the mouse, not to the nearest gap; a drag's end too.
  - Up and Down keep the caret's place in pixels, so they stay in line in tabs and wide characters.
  - Scrolling sideways reaches the longest line of the file, on screen or not (`editor/line_widths.rs`, from
    `EditorSizeManager`). A line that wasn't shown yet counts with its estimated width.
- **Checked:** how far it scrolls sideways, against the reference, to the pixel: long lines on screen and off, tabs, wide
  characters, folded and wrapped text, after deleting the longest line, both sides of a comparison.
- **Missing:**
  - Room for the "no usages" text after a line in Java, which widens IntelliJ's range.
  - The caret beside a wrap, past the row's end: it stays at the row's end. Inside tabs in column mode, where IntelliJ always
    allows it.
  - Undo puts a caret that was inside a tab before the tab.
  - Editor > Code Editing: the refactoring options, which renaming doesn't follow, and the autoreparse delay (language
    servers hear of each change at once); marked on the page.
  - View > Active Editor: Show Whitespaces, Line Numbers, Gutter Icons, Indent Guides and Breadcrumbs work, for the one editor;
    Bidi Text Direction is disabled.
  - Smooth scrolling (`glide.rs`): comparisons jump instead of gliding; the wheel moves as the system sends it.
  - Font size: not in comparisons or terminals; no balloon for a comparison's editor.
- **Differs:** IntelliJ has method separators for Java, Kotlin and Python; Jolt has them for Java, Python, Rust, Go, TypeScript,
  JavaScript and C++, all but Python by Java's rule.
- **Differs:** IntelliJ rounds how many cells a ligature covers, so that with letter spacing `|||>` is up to half a spacing right of
  their middle. The Java runtime draws an emoji smaller than the system does, in as wide a cell.
- **Differs:** with a caret inside a tab at a line's start, cloned there or shown there with the option off, IntelliJ's place
  depends on which way the caret moved last. Its width of a tab narrower than 4 columns can be one too many: Right takes one
  press more there.
- **Checked:** carets past ends and in tabs against the reference: 123 sequences of moves, typing, deleting and cloning, with
  both options, either and none; 40 clicks and drags; 6 with Undo and Redo; saving; the look in light. Only the differences above.
- **Not checked:** the same in dark, in comparisons and split editors; completion, block comments and live templates past an end.
- **Checked:** letter spacing of 0.1, -0.1, 0.15 (dark) and 0.2 with ligatures against the reference: text, tabs, wide characters,
  accents, wrapped rows, selections, several carets and the block caret. Only the two differences above.
- **Not checked:** letter spacing beside inlay hints, in comparisons, with scripts that join their letters or run from right to
  left; a selected line break in a font that isn't monospaced; a color scheme's own letter spacing.
- **Not checked:** separators for other languages than Java, below code lens rows, in comparisons and previews.
- **Checked:** the Code Editing page against the reference, light: only text smoothing differs. Higher stripe marks
  (4 pixels at most, as in IntelliJ) have the same height and left edge.
- **Differs:** the block caret covers a whole emoji or letter with its accent, IntelliJ's the first half. A fade has fewer steps where
  drawing a frame takes long: IntelliJ repaints the caret alone.
- **Checked:** the caret's way and opacity over time against the numbers of IntelliJ's classes, for 8 series of moves; the
  bar and the block at 17 places each, in tabs, wide characters, columns and selections, light, the block with full
  height in dark. Only text smoothing differs. Not checked: fades and glides on screen, beside hints, right-to-left text.
- **Checked:** which of 14 moves glide and which jump, against the reference, for up to a tenth of a second. Not checked: sideways glides, wrapped text.
- **Checked:** the font size's gutter and line height at every size from 8 to 41, scroll positions after 132 wheel turns in each mode, the
    balloon in light and dark, hovered and with the link off. Not checked: wrapped or folded text, a view scrolled
    sideways, gutter icons and change markers when zoomed.
- **Not checked:** the tooltip delay against the reference.

### Navigation and search

| Feature | What it is | Status |
|---|---|---|
| [Search Everywhere](#search-everywhere) | Go to File, actions and other contributors | Partial |
| [Go to Line](#go-to-line) | Jump to a line and column | Partial: not in the editors of dialogs |
| [Find in Files](#find-in-files) | Project-wide text search and replace | Partial |
| [Find tool window](#find-tool-window) | A search's results in a tree, by tab | Partial |
| [Recent files and locations](#recent-files-and-locations) | Navigation history, Back and Forward | Partial |
| [Bookmarks](#bookmarks) | Line and file bookmarks | Partial |
| [Project view](#project-view) | Project tree, nesting, compact folders, file operations | Partial |
| [Select In and File Path](#select-in-and-file-path) | Showing a file in a tool window or the file manager | Partial |
| [File structure](#file-structure) | Structure popup and tool window | Partial |
| [Go to declaration](#go-to-declaration) | Going from a name to its declaration, type or implementations | Partial |
| [Find Usages](#find-usages) | A name's usages in the Find tool window | Partial |
| [Hierarchies](#hierarchies) | Callers and callees, supertypes and subtypes | Partial |
| [Go to symbol](#search-everywhere) | Classes and symbols by name | Partial: in Search Everywhere |

#### File structure

- **Works** (`file_structure_popup.rs`), in files whose language server knows what they declare; for others the popup says
  "No structure":
  - The File Structure popup (⌘F12, Navigate menu): the file's symbols as a tree with their details, the one the
    caret is in selected. It keeps its size and place for each project.
  - Typing, or pasting with ⌘V, searches the names and narrows the tree down to the matches and what they are in;
    of equal matches, the one nearest the caret's symbol is selected. The gear's menu turns narrowing down off.
  - Enter, F4 and a click go to the symbol. Escape ends the search, then closes the popup.
  - The Structure tool window (⌘7, `structure_view.rs`): the same tree for the selected editor's file, or for the
    file selected in the Project tool window while that has the focus. It follows edits and keeps what is expanded
    and selected for each file.
  - There, a click or an arrow key shows the symbol in the editor; a double click, Enter and Jump to Source go to it.
    Typing searches. The gear's menu has Expand All, Collapse All, Navigate with Single Click and Always Select Opened
    Element (the symbol the caret is in, a second after it moves).
  - Its context menu, whose file actions act on the file.
- **Differs:** a search never selects the file itself, which doesn't show; in IntelliJ, Enter then goes nowhere.
- **Missing:**
  - Find Usages, Rename and Copy for a symbol in the tool window's menu; IntelliJ has them for its own languages only.
  - The selection in other tool windows than Project choosing the file; folders and modules.
  - Checkboxes and sorting (inherited members, by kind, alphabetically): IntelliJ has none either for what comes
    from a language server.
  - Files without a language server, and structure from tree-sitter for them.
  - The popup following edits while it is open; the icon that shows it is updating.
- **Checked:** against the reference's popup for a Java file, light and dark: size, place, title, toolbar, first rows,
  search field, "not found", the gear's menu. Only text and icon edges differ. Without a structure, also while searching. In Jolt with ty: each key and
  click above, resizing. The tool window, light: header, gear menu, context menu, "No structure"; in Jolt also edits,
  undo, switching files, both gear options, and Go.
- **Not checked:** the popup's edges on screen, Rust, deprecated symbols, the tool window in dark or docked
  elsewhere.

#### Search Everywhere

- **Works:**
  - Files, Actions and Text, and All with them all, text matches last; the search runs in the background and
    keeps the old results until the new ones come. A spinning icon in the field shows it runs
    (`HintHelper.setSearchInProgress`).
  - Files: names, folders before them, a line (`name:12`), several selected and opened at once. Names
    are in their Git status's color.
  - A name too long for its row takes the place at the right from its location, and is cut at the row's end; the mouse over it shows the rest.
  - Folders come after the files; opening one selects it in the Project tool window.
  - Filter: the file types on Files (kept for the project), the sources on All (kept for the app).
    All, None, Invert, several rows at once, resizing. "Reset filter" when it hides every result.
  - The project's configuration files (`.idea`, `*.iml`) are found by name in All Places only, and
    never by their text.
  - Classes and Symbols (⌘O, ⌥⌘O; `search_everywhere/symbols.rs`), from language servers: by name or path
    (`Shape::area`, `sha.ar`), in the scope or, in All Places, in libraries too. They are on All as well.
    Servers that take over .1 s on All add theirs to the list later. The filter leaves out languages.
  - Actions: names, descriptions and menu paths, the shortcut, the disabled ones on request.
  - Resizing by its edges and moving by its header. The size and place are kept per project and
    screen; without a pattern the popup stays compact, at the kept width.
  - Toggles (the editor's soft wraps, whitespaces, line numbers..., the Project view's options) have
    their menu path before their name and a switch at the right. Choosing one flips it and keeps the
    popup open. They act on the window under the popup.
  - Text: Match Case, Words, Regex, the file mask, more results as the list is scrolled.
  - Open in Find Window on all tabs but Actions: every result in a tab "Matches for 'x' in [Files]".
  - The scope chooser (⌥P, ⌥C), Include non-project items, and turning to All Places by itself
    when the project has nothing.
  - Keys: Up, Down (round), Shift with them, Page Up and Down, Tab, Shift+Tab, Enter, Shift+Enter
    (right split), Escape, ⌥Down and ⌥Up through the history, the tabs' own shortcuts.
  - Mouse: tabs, results, the history and scope lists, the row at the bottom with its link.
  - Preview (`PreviewAction`, off at first and remembered): the selected result under the others on
    All, Files and Text. A text result's matches are highlighted, a file is one highlight centered
    on its end, an action has no preview. The divider's place is kept.
  - Assign Shortcut (the link or ⌥⏎): the Keyboard Shortcut dialog, saved at once and working
    without a restart. One stroke or two, the keys that can't be typed from the plus icon's menu, the
    actions that have the shortcut already, and removing or keeping it on them.
  - F1: the documentation of the selected result beside it (see [Quick Documentation](#quick-documentation)).
  - With the preview on, a click only selects and a double click opens.
  - The preview only shows the text (`setRendererMode`): no caret, no keys but the popup's; the
    mouse selects and scrolls.
- **Differs, on purpose:** a class or symbol shows what it is in after its name, as IntelliJ's Java classes do;
  what IntelliJ finds through language servers doesn't. `::` separates names too, not only dots.
- **Not checked:** class and symbol rows against IntelliJ's, which has no server to ask in the reference build;
  they are drawn as the file rows are, which were compared.
- **Missing:**
  - Classes and Symbols find nothing until a file of the language is open, which starts its server, or
    while that still loads the project. Nothing in the popup says so.
  - Classes' `#member` after a name, and a line after the name of a class or symbol.
  - Symbols whose range a server only gives on request (`workspaceSymbol/resolve`).
  - Folders without any file in them aren't found.
  - The Filter list has no "Auto-detected by content", and one type for each language Jolt highlights.
  - The preview's right-click menu (IntelliJ's has only a disabled Cut and Paste), and the
    highlighting of the brace at its caret, which no editor has.
  - A file is previewed whole; where IntelliJ has a structure view for the language, it highlights
    the file's first declaration instead.
  - Assign Shortcut: pressing a modifier twice as a shortcut, the Tool Windows group
    in the actions' paths, names that actions set in code (`ToggleBookmark1`), and warning about
    macOS's own shortcuts (IntelliJ's link doesn't either, its Keymap page does).
  - An open popup menu leaves the focus ring on the field behind it; Swing takes the focus away while
    one shows. All of Jolt's menus do this.
  - Toggles Jolt doesn't run yet are listed as disabled, their switch always off.
  - Settings options, intentions, action groups and recent actions; action texts that change with
    the state.
  - `/` commands, hints for cut-off rows.
  - Making the popup shorter doesn't scroll the preview to keep its caret line in view.
  - Scopes: those Find in Files lacks too.
  - Files and actions come in one page.
- **Checked** (against the reference build): the header, field, rows, info row and empty texts on
  the All, Files, Actions and Text tabs, dark; the scope list and its place. The preview on Files
  and Text, dark, and with its divider at the top, light; its button hovered. The Filter popup, dark
  and light: rows, selection, hover, buttons, its place, its smallest size, what closes it, and its
  shadow on screen (dark). The Keyboard Shortcut dialog, dark and light: empty, set, two strokes,
  conflicts, resized, at its smallest; its menu on screen (dark), its tooltip's size and place, and the
  warning. Toggles' rows, dark and light: on and off, selected and not (the switch's curves differ
  only in smoothing). Its sizes while resized, compact and expanded, and its least size; enlarged, dark.
- **Differs:**
  - Actions of equal weight are in alphabetical order; IntelliJ's are in the order they arrive.
  - Turning to All Places clears the old results at once; IntelliJ keeps them until that search
    ends. Jolt has no index, so listing a folder of millions of files takes seconds.
  - The file icons, as elsewhere.
  - Open in Find Window shows the results as they come; IntelliJ shows a progress dialog first. The
    tab's title names Jolt's sources only (IntelliJ adds "Non-indexable files", "Recent Files"...).
- **Not checked:** dragging the popup by its header or edges with a real mouse, a place kept from
  another screen, the light theme and the
  history list against the reference, tooltips' texts and places.

#### Go to Line

- **Works** (`goto_line_dialog.rs`, `editor/go_to_line.rs`):
  - ⌘L, the Navigate menu and the status bar's caret position open the dialog, with the caret's place in it, selected.
  - In a comparison it goes to a line of the side with the focus, and the other side follows; also in a comparison over a dialog.
  - `line:column`, a line or a column alone, `+N` and `-N` from the caret's line; spaces, commas and other signs between them too.
    A number past the end goes to the last line or the line's end. What can't be read leaves the dialog open.
- **Checked** against the reference, light: the dialog as it opens and resized; 16 texts typed, with the caret after each. In a
  comparison: the dialog and four places from both sides.
- **Not checked:** relative lines with folded text (unit test only).
- **Missing:** the editors in dialogs, such as the previews.

#### Go to Declaration

- **Works**, with a language server that answers:
  - Go to Declaration (⌘B, ⌘-click), Type Declaration (⇧⌘B, ⇧⌘-click) and Implementation (⌥⌘B, ⌥⌘-click), and
    from the menus. Also into files outside the project, such as the standard library. Back returns.
  - On the declaration itself: its usages, in the [Show Usages popup](#show-usages).
  - The link under the mouse while the modifier is held, and the hand cursor.
  - Several targets: a list with IntelliJ's rows, sorted as it sorts them, with speed search.
  - The implementations list moves by its title, and its button shows them all in the Find tool window.
  - Nothing found: IntelliJ's hints ("Cannot find declaration to go to", "No implementations found").
  - The keymap's mouse shortcuts, so another keymap's clicks work.
- **Missing:**
  - Links inside files outside the project: they aren't opened in the server.
  - Mouse shortcuts on the Keymap page; the "Force touch" shortcut.
  - Files that only the server has (`workspace/textDocumentContent`), Go to Super Method.
- **Checked:** with rust-analyzer: each action by key and by click, one, two and no targets, the standard
  library, Back. Against the reference, dark and light: both lists, their speed search with and without a
  match, the error hint, the link's colors.
- **Not checked:** the lists' focused colors against the reference (it can't take the focus in the
  background); their shadows on screen; dragging the implementations list; Windows and Linux.

#### Links in the text

- **Works:**
  - Web addresses in comments and strings of every language with colors, in attributes and comments of HTML and XML, in values of
    JSON and YAML, in words of shell scripts, and in Markdown's text (`addresses.rs` in `jolt-syntax`, `web_links.rs`).
  - Links that a server knows (`textDocument/documentLink`): files and folders in HTML and CSS, `$ref` in JSON and YAML, crates in
    `Cargo.toml` (`document_links.rs`, `editor/links.rs`). They follow edits until the server answers again.
  - ⌘-click and Go to Declaration (⌘B) open the browser, the file, at a line if the link names one, or select the folder in the
    Project view. A file that isn't there: "Cannot find declaration to go to".
  - Pointing at a link says "Open in browser" with the keymap's click and shortcut, above the server's documentation if it has some.
- **Missing:**
  - The place an address names inside a page (`page.html#two` opens the page at its start); issue numbers as links (Issue
    Navigation); Markdown's own links to files and headings, which no server follows yet.
  - Addresses in lines longer than 4,096 bytes.
- **Differs:**
  - In YAML IntelliJ also underlines an anchor before the address; in shell scripts it ends the link at a `=`.
  - Addresses in Markdown's headings and bold text are bold.
- **Checked:** the underlines in XML, HTML, JSON, YAML, shell, Java, properties and Markdown files, and in folded text; the popup and
  the link's color with ⌘ against the reference, dark. Every kind of link by ⌘B, a web address and a missing file also by click.
- **Not checked:** the popup in light; links in inactive splits; Windows and Linux.

#### Go to Related Symbol

- **Works:** ⌃⌘↑, the Navigate menu and the editor's menu: between a C or C++ source file and its header, as clangd knows
  them. Nothing related: IntelliJ's red balloon at the caret, for 3 seconds.
- **Missing:** other things that belong together, such as a class and its tests, and so the list to choose from; the action
  for a file selected in the Project view.
- **Checked:** both ways, Back, C and C++. The balloon against the reference, dark: box, pointer and place.

#### Find Usages

- **Works**, with a language server that answers:
  - Find Usages (⌥F7, the editor's menu): the usages in the project, in a tab of the
    [Find tool window](#find-tool-window) with everything it has (grouping, preview, excluding).
  - Rerun, which follows the name as its file is edited; unsaved text counts.
  - The name searched for, under Targets, leads back to where it was searched from.
  - No usages: a balloon, whose link opens the options. No name at the caret: IntelliJ's hint.
  - The options dialog (Find Usages Settings…, ⌥⇧⌘F7; also the Settings button and the balloon's link): the scope, which stays
    the next searches' one, and whether the results get a tab of their own.
  - Recent Find Usages, in the Edit menu and in the menu of the results: the last 15 searches, Find in Files' and Replace in
    Files' too. Choosing one searches again.
- **Differs:**
  - A repeated search in a file that has been closed opens it, as servers look from open files only.
  - A repeated Replace in Files is a replace again; in IntelliJ it turns into a plain search.
  - The texts are those IntelliJ has for Java ("Usages of area", "area in Project Files"). For a language
    server it shows only a place ("main.rs:4:4").
  - The declaration isn't among the usages, as for Java.
- **Missing:**
  - The "…" button beside the scopes, which edits them.
  - The hint for a word that isn't a name (a keyword): it says there are no usages.
  - Kinds of usages (calls, reads, writes, imports): all are "Unclassified" but those in comments and
    strings. The filters for read and write access have no effect.
  - Find usages of a file from the Project view.
- **Checked:** with rust-analyzer: one, several and no usages, no name, a rerun after an unsaved edit,
  implementations in the tool window, every way to the options and recent searches. Against the reference, dark: the hint;
  dark and light: the implementations list with its button, the options dialog; light: the recent searches' lists.
- **Not checked:** many usages in a large project; other servers; underscores in the recent searches' names; Windows and Linux.

#### Hierarchies

- **Works**, with a language server that answers (rust-analyzer: calls only; gopls and ty: both):
  - Call Hierarchy (⌃⌥H) and Type Hierarchy (⌃H, Navigate menu) at the caret, in the Hierarchy tool window
    (`hierarchy_view.rs`). Callers or callees, supertypes or subtypes, asked for level by level on expanding.
  - The toolbar: the two views, sorting, Refresh (keeps what is expanded and selected), Autoscroll to Source, Expand
    All, Collapse All, pinning and closing the tab. A new hierarchy takes the selected tab's place unless it is pinned.
  - Enter and double click go to the source, a caller's to its first call; next and previous occurrence; speed search.
  - The popup menu: Base on This, the other view, and the file's own actions.
- **Missing:**
  - Method Hierarchy, the class view of both directions, scopes: servers don't have them.
  - Export to Text File. Find Usages and refactorings from the tree. Dragging an item out.
  - Refresh asks at the place the root was at: after lines were added above it, it can miss.
  - Hidden hierarchies are kept as they are, rather than built again when shown.
- **Differs:**
  - A caller's calls are counted, and it leads to the first, as in IntelliJ's Java hierarchies; its language server
    ones lead to the caller's name. The tab is named after the item, which those leave out. They have no popup menu.
  - Expand All stops after 1,000 items and at recursion, which IntelliJ's doesn't.
- **Checked:** Rust and Go: every button, the keys, tabs and the popup menu. Against the reference's Java call
  hierarchy, light: the header, toolbar and rows line up.
- **Not checked:** Python's answers; floating; the other sides of the frame.

#### Show Usages

- **Works**, with a language server that answers:
  - The popup (⌥⌘F7, the menus, ⌘B on a declaration): file, line and text in its syntax colors, the path in
    the bottom row, the caret's own usage tagged "Current".
  - Every scope of Find in Files, the current file and uncommitted changes too; remembered as Find Usages' scope.
  - Merging usages on one line, the short file path option, the source preview (a click then selects, a
    double click or Enter goes there).
  - The first 100, then "more usages"; "usages outside" a scope searches everywhere.
  - Pressed again, it searches All Places. ⌥F7 or the pin button moves the usages to the Find tool window.
  - Hints for no usages, the only usage, and usages all on one line, with a link to the options.
  - The gear and ⌥⇧⌘F7: the options dialog of [Find Usages](#find-usages), then the popup again.
  - Speed search, arrows, Home, End, Enter, Escape, hover selection, resizing, moving by its header.
- **Differs:** the title is the name and its place; IntelliJ's names the kind ("Method area(int)").
- **Missing:**
  - The filters hide nothing, as usages have no kinds; so no "filtered out" row, and no imports filter.
  - The File Structure option, clipping of long paths, local scopes, keeping the preview's proportion.
- **Checked:** against the reference, dark and light: the list; light: the preview, the options menu, the hints with their link;
  dark: the scope menu. With rust-analyzer: the keys and clicks above, "more usages" and timing on this
  repository (about 1.5 s for 100 usages).
- **Not checked:** the shadow and borders on screen; near the screen's edges; "usages outside" and the
  "Current" tag against the reference; other servers; Windows and Linux.

#### Find in Files

- **Works:**
  - Searching the project (In Project; Module, the project's one module; Scope's All Places) or a
    directory.
  - The popup is a window of its own (`FindPopupPanel.showUI`): rounded, the root's
    `PopupBorder`, sized and placed as `showUI` sizes it. It closes when another of the app's
    windows takes the focus, unless pinned; switching apps leaves it open (`canBeClosed`).
    It is a normal window the frame owns, not one floating over other apps.
  - The header (`FindPopupHeader`): bold title, the matches count in the info label, the File
    mask check box and its editable combo box (IntelliJ IDEA's recent masks, `*.java` selected),
    the filter and pin buttons, placed by the UI DSL's gaps on the title's baseline.
  - The search and replace fields are `SearchTextArea`s as IntelliJ's, shared with the editor's
    find bar; the replace field's option is Preserve case.
  - Replace: the selected usage's replacement, its row removed and the next one selected, the popup
    kept open. It is the default button, and Enter's action.
  - Replace All: after `showReplaceAllConfirmDialog`'s question (for more than one file), every
    usage in the scope, past the results' limit too.
  - The panel's own shortcuts: the mnemonics of the options, scopes, File mask, Open results in new
    tab and Replace All (⌃⌥ or ⌥ with the letter on macOS), ⌥⇧⏎ for Replace All, ⌥⇧⌫ to reset the filters, Escape and Enter from any control.
  - Tab goes through what `FindPopupPanel` lists: the fields, their options, File mask, the scope's box, the mask, Open results in
    new tab and the enabled buttons. Choosing a scope gives the focus to the search field, unless the replace field has it.
  - The scopes row: In Project, Module, Directory and Scope toggles (`ActionButtonWithText`, their
    mnemonics) and the scope's card.
  - The results' empty text (`message.type.search.query`, Searching…, Nothing found).
  - Errors (`getValidationInfo`): a missing directory, an empty or ";" separated file mask and a
    malformed replacement outline their field (not the replace field), and show in a popup over it
    when it has the focus.
  - File masks as IntelliJ reads them: any case, "!" excludes. With a mask and no text to find, the
    files themselves are the results.
  - The results: a `JBTable` with no header, rows `List.rowHeight` tall, drawn by
    `UsageTableCellRenderer`. That is the usage's text from `ChunkExtractor` (indent skipped,
    long lines cut around the match), its match marked, and the file and line on the right, dimmed
    in a repeated file. The selection is rounded and inset, always painted focused while the window
    is active.
  - The usages' texts in their syntax colors, here, in the Find tool window and in Search Everywhere.
  - No hover and no hints, as in IntelliJ (its table isn't straight in the viewport).
  - Results in IntelliJ's order: open files first, then by path, line and offset, the first
    result's file kept first.
  - Arrow keys from the search field, a click or a double click on a row.
  - `OnePixelSplitter` at a third, its divider in `Separator.color` kept clear of the text fields'
    insets.
  - The preview (`UsagePreviewPanel`): the title (file name, then its folder in the context help
    color) over a Jolt editor of the `PREVIEW` kind. It has no folding area, no extra lines or
    columns, no error stripe or inspection widget, and the VCS change markers. The usage is
    highlighted with `SEARCH_RESULT_ATTRIBUTES` and centered on the caret.
  - The preview edits the file: its text and undo history are the file's, in a tab or not, and
    the usages follow the changes (`RangeMarkerImpl.applyChange`).
  - Replace changes files without opening them (`FileDocumentManager`'s documents,
    `editor_area/documents.rs`): they stay unsaved until the next save, a change on disk
    meanwhile asks as for a tab, and a tab opened later has the change and its undo.
  - Results show as they are found, each file's rows at once, those of the search before staying
    until the first.
  - Results load a page at a time: 100 matches, then 50 more near the list's end, with "+" counts,
    a loading row and a spinning icon in the header.
  - Matches on one line share a row, all marked there and in the preview. Replace gives each a row.
  - Several results at once (`MULTIPLE_INTERVAL_SELECTION`): Cmd/Ctrl and Shift clicks, and drags.
    The preview highlights all of one file's, or says Several files selected; Replace takes them all.
  - Enter or a double click opens the selected usages (`navigateToSelectedUsage`): the last one,
    then each other, highlighted until the caret moves or the editor gets the focus.
  - Up, Down, the page keys and Find Next/Previous move the selection from the text fields
    (`ScrollingUtil`). A press on a row gives the focus to the search field.
  - Once Replace has removed every row: Nothing found, and Select item to preview.
  - Nothing found names the options used, with links to clear them or to search with Regex. So do a
    bad pattern and one that matches the empty string.
  - In the replace state with Regex on, a balloon in the preview with the selected usage's
    replacement (`UsagePreviewPanel`). It follows scrolling and hides with its match.
  - A malformed replacement disables Open in Find Window; Replace and Replace All say what is wrong.
  - The Directory scope (`FindPopupDirectoryChooser`): the folder and the recent ones, newest
    first; the "..." button's folder chooser; the Recursive toggle, its tooltip and ⌃⌥Y.
  - The folder comes from where the popup is asked for (`FindInProjectUtil.setDirectoryName`): the
    selected folder or file's folder, and an editor's file only adds its folder to the recent ones.
  - A folder that isn't there: Directory is not found, and the combo box's error outline.
  - The Scope scope (`PredefinedSearchScopeProviderImpl`): All Places (ignored files too), Project
    Files, without git-ignored ones, tracked by Git, Recently Viewed, Open Files, the module, Current
    File, All Changed Files, and only the uncommitted lines of all files or the current one.
  - Kept from one run to the next, as `FindSettings` keeps them: Match case, Words and Regex (the find
    bar's own apart), Recursive, the file mask and the recent masks, the scope and Open results in new
    tab. The other options, the folder and the texts last until the project closes.
  - Each project's recent searches, replacements and folders (`FindInProjectRecents`, 300 each).
  - It opens on the editor's selection (escaped with Regex on), else the open find bar's texts, else
    the last search.
  - ⇧⌘F and ⇧⌘R in the popup turn it into the other one; for a pinned popup, in the frame too.
  - The history lists (`Utils.showCompletionPopup`) and Show Search History's shortcut, shared with the
    find bar: 15 rows and a half, up to 200 wider than the field, longer texts cut off.
  - The module and scope lists (`ComboBoxPopup`): a window below the box, which keeps the focus; 10
    rows and a half, scrolling; speed search, red with Nothing to show when nothing matches; arrows,
    Home, End, page keys, Enter, Escape, Space; a click outside or on the box closes them.
  - Moving the window by any part no control takes (`WindowMoveListener`), and resizing it by its
    edges and corners (`WindowResizeListenerEx`), no smaller than four results and the preview's title.
  - Files of the same name show the folders that differ (`UniqueVFilePathBuilder`), and a long name
    its two ends.
  - The filter button and ⌃⌥F (`MyShowFilterPopupAction`): Anywhere, In or Except Comments, String
    Literals or both; a green dot while one is on. Comments and strings come from tree-sitter.
  - The results' context menu (`FindInFiles.Results.ContextMenu`): Copy Path/Reference for the
    selected files. As in IntelliJ, a right click doesn't select the row (on Windows it does).
  - Its place and size are remembered per project and screen (`WindowStateServiceImpl`), another
    project starting from the last one's (`DimensionService`); the splitter's position too.
  - The bottom panel: Open results in new tab, the ⌘⏎ hint (`MacKeymapUtil.RETURN`) and Open in
    Find Window, centered by MigLayout's rounding.
- **Checked:** against the reference at 649×558:
  - The empty popup: header, search field, scopes row and bottom panel.
  - The results for `fn` and for a cut-off line: rows, selection, match boxes, file column,
    divider, title, gutter, markers, highlight and scroll.
  - A second usage in the same file; no hover; no hint on a cut-off row.
  - The replace state: both fields focused and not, their options selected, the buttons, Replace
    All's tooltip and its question, the rows after a Replace, the window's level.
  - The emptied results after Replace, with an option used.
  - Islands Light, with an error: the panel fills the window (no border of its own there), and the
    window has the theme's appearance, so the system's line around it is a light one.
  - The error popups' sizes and texts, and their places over the replace and mask fields. Over the
    directory field the place is from the source only. On screen, with its shadow and rim, the replace
    field's is the same to the pixel; so are the history list's left edge and corner.
  - The mnemonics. ⌃⌥B is left alone, as in IntelliJ: the macOS keymap has it for Previous Word.
  - The Directory scope: its controls, a folder that isn't there, nothing found without
    subdirectories and the link that turns them on.
  - The window's first size and place, its smallest size in both states, and 1000×800.
  - Moving, every edge and corner, the cursors and remembering across a restart. With a real
    mouse, to the pixel: moving, the top left corner, the right and bottom edges. Not checked:
    Windows (not compiled), Linux (only `jolt-ui` compiled).
  - Replace in Files opened after a Find window at its smallest: 630 tall, as in IntelliJ on macOS.
  - The Scope scope: its controls, a name cut off, an icon in the box; its list at the top, at the
    end, searched, with nothing found, and the module's list.
  - The scope list's and the alert's shadow, rim, corners and level on screen.
  - The "..." button's chooser opens over the popup, and cancelling keeps the popup. Not checked:
    choosing a folder in it.
  - An alert over the popup: a click on the blocked main window brings that above the alert, in
    both, and Escape still closes the alert.
  - Several results: two of one file, three of two files, Shift, Cmd+Shift, a drag, none; replacing
    three; opening three from three files; opening one.
  - The arrows, page keys and Find Next/Previous: the row and the scroll after each. The other
    shortcuts in Jolt only.
  - Loading more: the counts, rows and scroll at each step down 480 matches; 300 matches on one
    line; the old rows and the spinning icon while searching; the loading row's icon. Replace's
    separate rows and replacing before the next page in Jolt only. Not checked: a document changing
    while a page loads.
  - The replacement balloon at 2x: a short, long, two-line, HTML-like and empty replacement, and none
    for a malformed one. A bad pattern and an empty match. The error alerts in Jolt only.
  - The same names, a long name, the context menu, and the Copy popup for one and two files. The menu's
    and the popup's shadows on screen not checked.
  - Several lines and a long line in the search field: its size, the results, and the hint naming Find
    Next's and Previous's keys. The replace field's in Jolt only.
  - The history lists: short, long, scrolling and with a two-line text, their places in the bar and the
    popup. The empty list, choosing from one and a restart in Jolt only.
  - The Tab order, with and without results and with a folder, in Jolt only.
  - The filter button: its tooltip, popup, icon with the dot, and Nothing found's options. The
    matches themselves in Jolt only (the reference has no lexer for Rust).
- **Differs:**
  - Project Files leaves out git-ignored files, as In Project does, besides excluded folders.
    IntelliJ leaves out only those.
  - Match boxes' rounded corners are antialiased differently (see Strokes snap to pixels).
  - The "..." button opens the system's folder chooser, where IntelliJ forces its own. It doesn't
    start at the current folder, and the popup isn't blocked meanwhile.
  - A usage's indent is always left out. IntelliJ shows it in files it has no lexer for.
  - Opening several usages of one open file: Jolt ends on the first, highlighted, as the source
    reads. IntelliJ was seen to end on the last, with no highlight; why isn't known.
  - Files are looked at many at once, as in IntelliJ, but the matches come by path. IntelliJ's order
    varies.
  - Each page goes on where the last ended. IntelliJ searches from the start again.
  - Opening several files: Jolt adds the tabs in the order opened, IntelliJ was seen to add them in
    the list's order.
- **Missing:**
  - Scrolling the results by a drag past the list's edge.
  - The scope's "..." button (`EditScopesDialog`, marked), so no named scopes.
  - Scopes: Project and Libraries, Scratches and Consoles, Recently Changed Files, Selection, Class
    Hierarchy, and each changelist's.
  - Moving on Wayland is up to the window manager, and the place isn't restored there.
  - In a file too large for highlighting, the filter finds no comments or strings.
  - The history lists' type-to-select (`BasicListUI`).
  - ⇧⌘F and ⇧⌘R in the popup ignore the preview's selection.
  - Custom scopes, pinning across sessions.
  - Form text fields, combo boxes and the tag and merge message areas still draw gpui's rounded
    borders (move them onto `jolt_ui::darcula`).

#### Find tool window

- **Works:**
  - Find in Files' Open in Find Window (⌘⏎), and Open results in new tab.
  - The find bar's Open Results in Find Window (⌥F7): its search in the whole file.
  - The tree: targets, usage types, modules, folders, files and results; Group By, merging of lines,
    speed search, Expand All and Collapse All.
  - Rerun, Settings, Next and Previous Occurrence (from the editor too), Preview Source.
  - Exclude, Include, Remove, Jump to Source, Open in Right Split, Copy.
  - Tabs: close, close others (Alt click too), close all, pin, next and previous.
  - Tabs that don't fit: the selected one scrolls into view, the wheel and a thin bar scroll them, the
    cut edges fade, and a button lists the hidden ones.
  - Search Everywhere's results: folders under "Unsorted results" (opening one selects it in the
    Project tool window), whole files, text; the filter buttons for read and write access,
    generated code and comments.
  - Replace: Replace All, which asks when it changes several files, and Replace for the selected ones.
  - Results follow edits. More than 1000 results ask first. Nothing found shows a balloon.
  - Results in the project's configuration files (`.idea`, `*.iml`, `*.ipr`, `*.iws`) are left out, and
    a balloon offers to include them. Find in Files leaves them out too.
- **Missing:**
  - Export to Text File, grouping by File Structure, Help.
  - The balloon's note on files too large to search.
  - Progress in the status bar and on the tab, and "Occurrence N of M" and the count of replaced
    results there.
  - A middle or Shift click on the header doesn't hide the tool window.
  - Search Everywhere's results: the Settings button (marked, it opens Find Usages' options) and the
    Imports filter, which only language plugins add.
  - Open in Right Split by an Alt double click, and ⇧⏎ for it in the Project view.
  - The tab overflow in the other tool windows' headers; dragging tabs.
- **Checked against IntelliJ:**
  - Dark and light: the header, one and two tabs, toolbar, tree, struck-out results, preview, the
    replace buttons and the nothing found balloon.
  - Dark: the balloon about configuration files, alone and under nothing found.
  - Dark: the find bar's results, the toolbar's tooltips (texts' widths and places), the Group By
    popup's place on screen.
  - By entries: the tree's menu, the tab's menu and Group By.
  - Search Everywhere's results: the tree, the toolbar and the tree's menus, dark; the tree and toolbar,
    light. The tab overflow, dark: the row, its bar while hovered, the hidden tabs' popup and its place.
- **Not checked:** the menus' places on screen, a pinned tab's icon, the too many results dialog, and the
  tab overflow in light.
  Dragging the splitter works, in Jolt only.
- **Differs:**
  - The first result is a few pixels off (4 in a new view, 15 for the find bar's results). Jolt
    scrolls as `TreeUtil.showRowCentered` does for the finished tree; IntelliJ's scroll ends
    earlier, which isn't explained yet.
  - IntelliJ's Java plugin calls Group by Directory "Package".
  - Results in strings and comments are grouped as such in every language Jolt highlights, and lines lose
    their indentation; IntelliJ does neither for languages it only knows from TextMate.
  - The project's folder as a result has the module icon; IntelliJ's has a mark of the product.

#### Recent files and locations

- **Works:** Back, Forward, Last and Next Edit Location, by menu, shortcut and the mouse's side buttons; Next and
  Previous Method, from the language server's symbols; Next and Previous Change.
  - Back also returns to a tab that was closed or left by Next Tab, Reopen Closed Tab or the hidden tabs' list.
  - All of them restore the carets, the selections and how far the text was scrolled, at once.
  - Recent Files (⌘E) and Recently Changed Files: the tool windows and the files side by side, Show edited only (⌘E
    again), speed search over both, opening in a tab, a right split (⇧Enter, the row's icon) or a new window (⇧F4),
    several files at once, Delete closing a file or hiding a tool window, F2 to the next file with errors.
    Open comparisons and logs are among the files.
  - The Switcher (⌃Tab): goes when Control is let go; a tool window's key opens it.
  - Recent Locations (⇧⌘E): each place with the lines around it, Show edited only (⇧⌘E again), typing filters by file,
    symbol and code, several places at once, Delete taking places out of the history; its size and place are kept.
- **Checked:** the caret after 14 mixed jumps in a file, against the reference, and the scroll place after 7, with a selection and
  in two files; Recent Files light and dark, searching,
  with and without matches, hovered, selected in each list, and the Switcher: size, place and pixels. Recent Locations
  light and dark, searching, with and without matches, and edited only: size, place and pixels.
- **Differs:**
  - Next Method follows IntelliJ's rule for Java in every language.
  - In Recent Files the line below tells a comparison's name; IntelliJ's shows an internal one, as "/TabPreviewDiffVirtualFile".
  - In Recent Locations the dark line number is the last match's or the first line's; IntelliJ's stays where the last
    search left it.
- **Missing:**
  - Recent Locations tells what a place is in only for files open in a language server.
  - Hierarchy isn't among the Switcher's tool windows, having no stripe button until it is used.
- **Not checked:** the wave under files with errors; the windows' edges on screen; Windows and Linux keys.

#### Bookmarks

- **Works:**
  - F3 toggles one on the caret's line, or on the file from the Project view, the navigation bar and a tab's menu; ⌥F3 picks its
    letter or digit in a popup, with a description; ⌃⇧1 to ⌃⇧9 put a digit at once and ⌃1 to ⌃9 go there.
  - Several files at once (Add Bookmarks…, Bookmark Open Tabs…) and the dialogs for making and choosing a list. A letter or digit
    that is taken asks whether to move it.
  - Editing the description, removing the letter or digit, going to the next and previous one, in the file or in all.
  - In the gutter: the icons with their tooltip (gone after a press, a key, scrolling or once the mouse is elsewhere) and menu;
    ⌘-click on a line toggles one, a middle or ⌥-click edits its description.
    Marks beside the scroll bar.
  - They stay with their line as the text changes, here or on disk, and with a file or folder that is renamed or moved. One whose
    line is gone waits, grey, for its text to come back.
  - Kept with the project, with its lists and which is the default one.
  - The Bookmarks tool window (`bookmarks/view.rs`): the lists, their files, folders with what is in them, and lines, under their
    file or not. A preview beside them, also while docked at the bottom.
    - Making, renaming, sorting, deleting and choosing the default list; moving rows by ⌥⇧↑ and ⌥⇧↓ or by dragging them, dropping
      files and tabs on a list; opening all of a list; stepping through them (⌥⌘↓ and ⌥⌘↑).
    - The gear menu's options: grouping lines, the preview, opening with one click or in the preview tab, asking before lists are
      deleted or a letter is moved.
    - Speed search, tooltips, Select In | Bookmarks, and the text for an empty window with its links.
  - ⌘F3 shows the same tree and preview in a popup that keeps its size; the letters and digits go to their bookmark there.
    Go to Mnemonic Bookmark lists only those with one.
- **Missing:**
  - Alt or ⌃⌥ with a letter for the buttons of the ⌥F3 popup.
  - Icons, and the click to toggle one, in comparisons.
  - The empty window's help link does nothing.
- **Checked** against the reference:
  - The gutter, stripe and tooltips, light and dark, with folded and wrapped lines, long texts and four font sizes; the ⌥F3 popup;
    the four dialogs; the menus.
  - 28 edits and 6 changes on disk: the same bookmarks but for what is under Differs. 20 jumps, toggles and clicks.
  - The tool window docked left and at the bottom and floating, light and dark: rows, header, menus, options, every key, drags and
    drops, the preview, empty. The two popups with their keys. Find in Files' preview with bookmarks.
  - In Jolt only: the ⌥F3 popup's keys, renaming and moving files, detached windows.
- **Differs:**
  - Expand All stops at 20,000 rows; IntelliJ goes on through every folder in the lists.
  - What a folder in a list holds is always in the Project view's order; IntelliJ's is so only once that window was open.
  - Joining lines and typing over several of them remember the text that was there; IntelliJ some text from the middle of the change.
  - A taken letter or digit asks too when there are several lists; IntelliJ fails to add it then.
  - ⌘-click below the text does nothing; IntelliJ marks a line that doesn't exist.
- **Not checked:** the popups' edges on screen; the drag image; the preview of a Java file.

#### Project view

- **Works:**
  - The header and gear menu; Expand opens the selection level by level.
  - Multiple selection with Cmd and Shift clicks; Delete takes them all.
  - Rename (⇧F6) and Delete (Delete, Backspace) from the keyboard.
  - [Copy, Move, Cut and Paste](#copying-and-moving-files), dragging, and undoing all of them, new files and deletions.
  - After a move or rename the selection stays where it was, or goes to the row beside it. Empty folders have no arrow.
  - Names have their git status's color, those of ignored files and folders too, as in tabs and lists of files. Folders with changed
    files have one if Settings | Version Control | Confirmation says so.
  - A red wave under the names of files in which the language servers found errors, as in editor tabs and their hidden ones' list, the
    Switcher, Recent Files, Search Everywhere, the Commit window, and the dialogs for a rollback and for adding files. Here the folders
    they are in have it too, up to the project's, or the file they are nested under. [Marks in the scroll bar](#marks-in-scroll-bars) for the same rows, but not
    for folders that are open.
- **Missing:**
  - The system's own icons for binary files of unknown type (`NativeIconProvider`), here and in all lists of files.
  - Compare takes only the clicked file.
  - No menu for "Scratches and Consoles", nor with nothing selected.
  - Find Usages, Local History, Apply Patch and most of the Git submenu are disabled.
  - Safe delete looks for no usages. Deleting read-only files asks nothing.
  - The Rename dialog: searching comments and strings, the scope and Preview (marked). "Search for references" works and is
    remembered, for files and folders apart.
- **Differs:**
  - Folder comparison isn't a port: it is a list of differing files, IntelliJ has `DirDiff`.
  - The wave is under every file that a server reports. IntelliJ leaves out those that aren't open in the server.
- **Checked** against the reference, dark: the questions before deleting folders, what Undo is called in the menu.
- **Checked** in both Islands themes: the waves with four made-up files with errors, one of them in a closed folder; the marks for them
  in dark, going through them by F2. The waves in tabs, selected and not, and in their hidden ones' list in dark, in Search Everywhere
  in both, in the Commit window in light: their pixels are within 3 levels of the reference's.
- **Not checked:** the waves in the staging area and the two dialogs.

#### Select In and File Path

- **Works** (`workbench/select_in.rs`, `file_path_popup.rs`), for the editor's file or what is selected in the Project view,
  the navigation bar, the Commit and Structure tool windows, and the files of the log and the Changes window:
  - Select In… (⌥F1, Navigate menu): Project View, File Structure (selects the symbol the caret is in), Navigation Bar, Commit,
    Bookmarks, Web Browser (after saving) and Reveal in Finder. What can't show the file is disabled.
  - Project View's ⋮ or Right lists Project, Packages and Scope, and Scope's the scopes that have the file. Chosen itself, it
    keeps the pane that shows if that has the file, else takes another scope for a scope, else Project.
  - File Path (⌥⌘F12, Navigate menu and the Open In menus): the file and the folders it is in; the one chosen shows in Finder.
  - Keys: 1 to 9, 0, then letters choose; Left and Escape go back a step. A click elsewhere closes all steps.
  - Select Opened File, the Project view's button, goes to a scope that has the file; it hides while the view follows the editor.
    Select File in Project View from Search Everywhere.
- **Missing:** Open In | Terminal (marked). IntelliJ also lists Coverage,
  Project Structure and Maven, from Java's plugins.
- **Checked:** against the reference, light: both popups and their steps (sizes, places, pixels) for an untracked and a changed
  file and a folder, from the editor, the Project view and the Commit window; where Project View, Navigation Bar, Commit and
  File Structure lead; Select Opened File from All Changed Files; the menus' entries. In Jolt only: the browser and the file
  manager (what they are asked to open), File Structure with rust-analyzer, the mouse on ⋮.
- **Not checked:** dark, going back to a step's parent by a click, the staging area's tree, detached windows.

#### Copying and moving files

`transfer_dialogs.rs`, `workbench/transfers.rs`, `project_view/dragging.rs` and `editor_area/dropped_files.rs` in `jolt-workbench`,
`path_field.rs`, `path_completion.rs` and `tree/dragging.rs` in `jolt-ui`.

- **Works:**
  - The Copy (F5) and Move (F6) dialogs, for one or several files and folders: new name, target folder with its history, a folder
    chooser, "Open in editor". A target that isn't there is made.
  - Path completion (⌃Space, and while typing after that): folders by the start of their names, Tab replaces the rest, the list beside the text.
  - Existing files: one list for a copy ("Checked files will be overwritten"); Skip or Overwrite, also for all, for a move.
  - Cut, Copy and Paste of files, with other apps too on macOS. Cut rows are grey until pasted; Escape forgets them.
  - Dragging rows onto a folder moves them, with ⌥ (Ctrl elsewhere) it copies them, both through the dialogs. The rows' image follows
    the pointer, the target is outlined, the tree scrolls at its edges, Escape cancels.
  - Rows and files from other apps dropped on an editor or its tabs open there; a folder is selected in the tree. Rows dragged out of
    the window are files for other apps.
  - A copy, move or paste is one step to undo, overwritten files included. Editors, Git and what the language servers know follow a move.
- **Missing:**
  - Path variables (`$HOME$`) in the completion.
  - Cut and copied files for other apps on Linux and Windows.
  - "Clone…" (`CloneElement`), and updating references of moved code beyond what servers do.
  - The caret where a file dragged over an editor's text would drop.
- **Differs:**
  - A text file is copied as it is; IntelliJ writes its text anew, with its own line ends and encoding.
  - IntelliJ makes the target folder before it asks about existing files, and leaves it there after Cancel and Undo.
  - The dragged rows' image lists them from top to bottom; IntelliJ's in the order they were selected.
  - Outside the window the system's file icons follow the pointer in place of the image.
  - Several files moved outside the project aren't one step to undo.
- **Checked** against the reference: both dialogs, their history, completion and errors, existing files, the move questions, the drag
  image, the highlight, 14 drops; dark, partly light and compact. The same sizes, places and pixels but for text smoothing. What is
  on disk after Skip, Overwrite, both for all, undo and redo.
- **Not checked:** real drags from and to Finder; pointers and window edges on screen; 20 or more dragged rows live; Windows and Linux.

### Code insight

| Feature | What it is | Status | Notes |
|---|---|---|---|
| PSI and indexes | Language model behind highlighting, completion and refactorings | Replaced | Language servers through LSP |
| [Syntax highlighting](#syntax-highlighting) | Coloring code by language | Partial | tree-sitter (`jolt-syntax`) and language servers, by the color scheme's keys |
| Semantic highlighting | Each local variable and parameter its own color (`RainbowHighlighter`) | Todo | Colors by what a name is come from language servers, see [Syntax highlighting](#syntax-highlighting) |
| Errors in the editor | Underlines, stripe marks, counts and going from one to the next | Partial | From language servers (see [Errors in the editor](#errors-in-the-editor)) |
| Completion | Suggestions while typing and by ⌃Space | Partial | From language servers (see [Completion](#completion)) |
| [Commands after a dot](#commands-after-a-dot) | Refactorings, fixes and other actions in the list of suggestions, by `.` or `..` | Partial | From the code itself and language servers |
| Quick fixes and context actions | What can be done at a place, in a problem's popup and by ⌥⏎ | Partial | From language servers (see [Quick fixes](#quick-fixes-and-context-actions)) |
| [Parameter info](#parameter-info) | What the call at the caret takes, by ⌘P and after `(` | Partial | From language servers |
| [Quick Documentation](#quick-documentation) and [Quick Definition](#quick-definition) | A symbol's documentation or source in a popup | Partial | From language servers |
| Problems tool window | Diagnostics for the file and project | Partial | See [Problems tool window](#problems-tool-window) |
| [Refactorings](#rename-reformat-code-and-optimize-imports) | Rename, extract and others | Partial | Rename, extract and inline by language servers; what else they offer is in ⌥⏎ |
| [Reformat Code](#rename-reformat-code-and-optimize-imports) | Formatting a file or selection | Partial | By language servers |
| Structural editing | Actions that know the code: [Move Statement, Move Element](#moving-statements-and-elements), [Complete Current Statement](#completing-statements), [Unwrap/Remove](#unwrapremove), [Surround With](#surround-with) | Partial | By tree-sitter |
| Indexing and cache management | Index status and Invalidate Caches | Unsupported | Language servers manage their own indexes |
| Project Structure | SDK and module configuration | Unsupported | Build tools and language servers own this |

#### Completion

`completion.rs` in `jolt-lsp`, `editor/completion.rs` and `editor/snippet.rs` in `jolt-editor`,
`lookup_popup.rs` in `jolt-ui`, `language_servers.rs` in `jolt-workbench`.

- **Works:**
  - The list opens by typing a letter or one of the server's characters (`.` and `::` in Rust), and by
    ⌃Space. A single suggestion asked for is inserted at once.
  - Matching by parts of words, the first letter's case counting; IntelliJ's order: what starts with
    the text first, then the server's order.
  - ↑, ↓, Page Up, Page Down, Escape; Enter inserts, Tab replaces the rest of the word, ⌃. adds a dot;
    Backspace, ← and → narrow and widen. A click selects, a double click inserts. Once an item is chosen by
    hand, `.`, `,`, `;`, `(` and the like insert it too.
  - Type-Matching Completion (⌃⇧Space): the server's suggestions only, without words, templates and commands.
  - Calls: a function goes in with its parentheses, the caret between them if it takes something, else after them. `(` always
    goes between them; `.`, `,`, `;` and the like come after them. Parentheses already there are used. Tab leaves them.
    Settings: no parentheses, or the parameters' names to go through with Tab.
  - What comes with an item: imports elsewhere in the file, in the same undo step; the server's command.
  - Snippets: Tab and Enter go to the next place, ⇧Tab to the one before, Escape first drops the selection, then ends it.
    Places with the same number say the same while typing, in one step to undo; a place with choices lists them; the
    file's name, path, line and the like are filled in. Undo and Redo keep the snippet going.
  - At every caret where the same text is typed.
  - Words of the file: in plain text and comments when asked for, and in code without a server while typing too.
  - Names of files in paths (`paths.rs` in `jolt-syntax`, `editor/path_suggestions.rs`): what is in the folder that the path
    leads to, with a picture's size. They replace what a language server says of files, except in strings.
    - Where: addresses in HTML (`href`, `src`, `srcset`, `action`, `poster` and the like), what XML files include, `url()` and
      `@import` in CSS, links and pictures in Markdown, `./a` between backticks and `@a` there, `$schema` in JSON, absolute
      paths in shell scripts, strings in code (only when asked for).
    - Files of the project by their paths for `@name`, `/name` and `./name` in Markdown's paragraphs, those opened last first.
    - Asking again searches the whole project, for files of the type that fits there; a third time for files of any type. The
      one chosen is inserted with its path.
    - Names are written as the place needs it: `b%20c.png` in an address, `a\(b\).txt` in Markdown, `a\ b` in a shell.
    - A `/` goes on with the next folder. Tab replaces the name at the caret and keeps the rest of the path.
  - Cyclic Expand Word (⌥/, and ⌥⇧/ backward): the words of the file that start so, nearest first, then those of the other
    open files. The word it came from is highlighted until the next key.
  - While a server takes longer than two seconds the list asked for shows empty, with a spinner; typing goes on in it. Then a
    single suggestion isn't inserted by itself.
  - Documentation beside the list with F1 or from the list's menu, then for each item selected. A
    setting shows it by itself.
  - The menu: Sort by Name, Quick Documentation, Code Completion Settings.
  - The rest of a selected item that is too wide shows past the list's edge, unless the documentation is there.
  - What was chosen before comes first among equals, by language, over restarts (`completion_statistics.rs`). A choice counts
    after the next one or after 20 seconds, unless its text is changed before. A server's own order wins.
  - Tips in the bottom line, with Next Tip: that Tab overwrites the identifier the caret is in, and that ⌃. adds a dot. Each
    stops for a while once it is used, and for good once it is known (`feature_usage.rs`).
  - [Commands](#commands-after-a-dot) and [postfix templates](#postfix-templates) after a dot.
  - The list resizes by its edges, and keeps how wide (from 500 pixels) and how many rows (from 5) it was made.
  - Settings > Editor > General > Code Completion > Popup: matching case, inserting a single suggestion,
    the order, opening while typing, inserting by characters, the documentation and its delay, parentheses, parameters' names.
- **Missing:**
  - The Inline settings page is empty. The Popup page has no option for tag names in HTML text, nor the link to the classes
    left out (`Configure classes excluded from completion`, for imports in Java).
  - Parentheses in TypeScript and JavaScript: their server sends only a function's name, and has no option for more.
  - Quick Definition of an item: servers don't say where a suggestion is declared. The light bulb with an item's own
    actions (⌥⏎ in the list) is there for live templates; IntelliJ has other such actions only for Java.
  - Suggestions without a server: text of other strings.
  - Paths: a second ⌃Space after a single name was inserted at once (IntelliJ takes that back and searches the project); in
    code, the folders of the language's own sources; `~` in Python; names after `#`; classes and ids in HTML.
  - Snippets: transformations are left out, as in IntelliJ; several carets get plain text; code actions' snippets show
    the names of variables, not their values.
  - The type of a suggestion in the row where a server gives it only for the selected one (TypeScript).
- **Checked:** the same made-up suggestions in both, dark and light: size, place and pixels, plain, longer
  than eleven rows, a wide item, struck out and bold ones, the menu. With rust-analyzer: variables, fields,
  functions with parameters, imports, undo, documentation. Keys as macOS sends them; three carets. Words of a text file:
  19 lists. Snippets: 20 steps with repeated places, choices, variables, undo and leaving a place, and their pixels. Cyclic
  Expand Word: 240 runs with one other file open, its highlight and stripe mark. Calls: chosen by Enter, Tab, `(`, `.`, `;` and
  `,` with rust-analyzer, gopls, clangd, ty and TypeScript, at two carets, with each setting. A color's icon in CSS. Paths: about
  100 cases in HTML, Markdown, XML and shell scripts by their lists and what typing, Enter and Tab write, nine lists by their pixels.
- **Differs:** in paths, a `/` lists the next folder in HTML too, where IntelliJ keeps an empty list or shows none; pictures of SVG
  count as pictures; `@name` and `/name` in Markdown find any file of the project, where IntelliJ stops after 1,000 names, those of
  libraries among them; strings in code start from the file's folder and the project's, not from source roots.
  In a list both longer than eleven rows and cut at 500 pixels, IntelliJ draws the types
  14 pixels further right, under the scroll bar. A word that starts with digits (`12ab`) replaces all
  that is typed of it; IntelliJ leaves the digits and inserts them again. The list moves along when the editor scrolls.
  Typing in a snippet's earlier place keeps what was typed in later ones; IntelliJ puts their first texts back. The rules for
  calls are those IntelliJ has for Java; from a language server it inserts the text as it comes.
- **Not checked:** paths in dark, and against the reference those in CSS, JSON, Rust and Python (tried in Jolt); the shadow and
  edges on the screen (it was locked), the selected row's gray look against the reference, the list above its line, 1x screens,
  other servers, Windows and Linux.

#### Commands after a dot

IntelliJ's command completion. `command_completion.rs` and `editor/offered_commands.rs` in `jolt-editor`, `commands.rs` in
`jolt-syntax`, `supposition.rs` in `jolt-lsp`, `command_actions.rs` in `jolt-workbench`.

- **Works:** `total..rename` renames `total`: what can be done with the code before a dot is in the list of suggestions.
  - After one dot under "Commands", behind the other suggestions; after two only these and postfix templates. After a name, a
    statement, a closing brace or bracket, a declaration, and on an empty line. Dots in comments show nothing by themselves,
    ⌃Space does.
  - From the code itself, in every language with colors: comment and uncomment, delete, surround, copy reference, live templates.
  - With a language server: fixes of the problems there, what else ⌥⏎ offers there, rename, reformat the part, optimize imports,
    introduce, extract, inline, go to the declaration and members, usages, documentation, parameter info, hierarchies.
  - A command is found by its words and by other names for it ("remove" for Delete element, which the row then tells).
  - What is typed for it goes before it runs, and one undo takes back both. The caret goes where IntelliJ leaves it.
  - A name can be typed ahead of a server's answer.
  - The code that the selected one is about is highlighted. Beside the list is what it changes, or what it does; F1 hides that.
  - A hint tells of the second dot, six times.
  - Servers are asked as if the dots weren't there, so they don't stop at the broken line. Its errors aren't shown meanwhile.
  - Settings > Editor > General > Code Completion > Popup: turning them off, and not having them as a group of their own.
    Code > Code Completion > Enable Command Completion does the first too.
- **Missing:**
  - Safe delete, Change signature, Type info, Copy and Move of types, Generate, Create method from usage, Go to super method.
  - Mistyped names: IntelliJ allows one wrong letter, and some far matches.
  - In read-only files, where IntelliJ has a field for the name in the text (its setting is marked).
- **Checked** against the reference in Java, which has no server in Jolt: the lists at 25 places, their order, the text and caret after
  8 commands and their undo, the list's place while typing. The same pixels: the list in dark and light, as a group and not, the preview, its texts,
  the hint, the highlighted code, the settings and their help. By use: fixes, assists, rename, inline, introduce, extract and
  reformat in Rust; Go and Python in part.
- **Differs:**
  - In Rust, C# and Ruby `..` makes a range, so after an expression only one dot lists commands.
  - Right after a fast `..` IntelliJ shows no list until a letter follows.
  - What is typed is highlighted in a postfix template after two dots, too.
- **Not checked:** the windows' edges on screen, Windows' and Linux's keys, several carets (they get no commands), long lists of
  a server's actions.

#### Parameter info

`signature_help.rs` in `jolt-lsp`, `editor/parameter_info.rs` in `jolt-editor`, `parameter_info.rs` in
`jolt-ui`.

- **Works:**
  - ⌘P shows what the call at the caret takes, the current parameter in bold.
  - It shows by itself a second after `(` or `,` (the server's characters), and after choosing a function
    from the suggestions. A setting turns this off or changes the delay.
  - It follows the caret and the text, and ends outside the call.
  - Escape and a press elsewhere hide it, and so do scrolling its line away and selecting another tab.
  - Only the parameters show, or `<no parameters>`; with "Show full method signatures" the name and what it returns too.
  - Long signatures break after commas; more than about 20 rows scroll.
  - Below the line when the suggestions are above it.
- **Missing:**
  - Going through overloads by keys, which IntelliJ has for Java only and with an option that is off by default.
  - A window of its own over or under the suggestions when it fits nowhere else.
  - A parameter's documentation, which servers send and IntelliJ doesn't show either.
- **Differs:** all of a server's signatures show with the matching one marked, as for Java; IntelliJ shows
  only the matching one of a language server's. It also shows a server's whole signature whatever the setting for full ones,
  which only Java follows there.
- **Checked:** the same made-up signatures in both, dark and light: one, three and a broken one; same
  sizes, places and colors, only text smoothing differs. With rust-analyzer: typing, moving between
  parameters, choosing a suggestion, hiding.
- **Not checked:** the suggestions above their line, more than 20 rows, compact mode, 1x screens, other servers, Windows and Linux.

#### Changes of several files

`editor_area/commands.rs` and `cannot_undo_dialog.rs` in `jolt-workbench`, `editor/commands.rs` in
`jolt-editor`.

- **Works:**
  - What a fix or Replace in Files does to several files, or to the files themselves, is one step to undo
    and redo, from any of them or from the editor it was started in.
  - It asks first ("Undo Extract module to file?"). What a server changes by itself is undone without
    asking.
  - After a later change of several files, it offers to undo that one first. A file changed since gives the
    Cannot Undo dialog with the files; a double click or Enter opens one.
  - It still works after the files were saved, or closed with the same text. A deleted file comes back with
    its content and permissions.
  - Outside the editors (the Project tool window), Undo and Redo take the last such step: files made, deleted, renamed, copied or
    moved. A file opened later can undo what was done to it before.
  - The Edit menu says what it is ("Undo Move").
- **Missing:**
  - More than 20 MB deleted at once can't be undone, which the dialog says.
- **Checked:** the questions and the Cannot Undo dialog against the reference after the same changes, dark
  and light: when each comes, sizes, places and pixels but for text smoothing. Undo and redo of made,
  renamed and deleted files, before and after saving.
- **Not checked:** the dialog resized, with many files, and its second text (what can't be undone); a
  double click in it; split editors; Windows and Linux.

#### Quick fixes and context actions

`code_actions.rs` in `jolt-lsp`, `editor/context_actions.rs`, `editor/light_bulb.rs`, `editor/excerpt.rs`
and `editor/hover_popup.rs` in `jolt-editor`, `editor_area/context_actions.rs`, `intention_preview.rs` and `language_servers.rs` in `jolt-workbench`.

- **Works:**
  - A problem's popup shows its first fix as a link (⌥⇧⏎) and "More actions..." (⌥⏎), or
    "Loading actions..." while the server takes long. Its ⋮ menu hides and shows them, which is kept.
  - Show Context Actions (⌥⏎): the fixes at the caret, or else those of the line's first errors, then
    the server's other actions, with bulbs, a line between the groups and speed search. ⌥⏎ again
    chooses the selected one. The first link of a banner over the editor is there too, between them: "Enable" over an
    `.editorconfig` that isn't used.
  - The light bulb, 0.8 s after the caret stops where something can be done: red for an error's fixes. In
    the caret's line if there is room, else over it. Hovering shows its border, arrow and tooltip, a click
    the list; keys hide it. "Show intention bulb" in Settings turns it off.
  - Beside the list, a preview of what the selected action does to the file: the changed lines with their
    numbers, the changed words marked. F1 or a setting turns it on and off.
  - The changes: text in open and closed files; files made, renamed, moved and deleted (to the trash); the
    server's own commands and the edits they ask for (`workspace/applyEdit`). All or none are made, only
    in the project, and not if the text has changed meanwhile.
  - Snippets: the first in the active editor goes live, its places filled in with Tab; others are plain
    text.
  - Undo and redo: see [Changes of several files](#changes-of-several-files).
- **Differs, on purpose:**
  - Actions keep the server's order, where IntelliJ sorts them by name.
  - The compiler's problems and suggestions are for the files as last saved. Jolt moves both along with
    unsaved edits, and leaves out a suggestion only if the text it replaces has changed (see
    `docs/fork-candidates.md`).
  - A fix takes its problem away at once, where the compiler would only after a save; undo brings it back.
  - A failure shows a hint; IntelliJ does nothing.
- **Missing:**
  - Files changed without a tab stay unsaved until Save All, as with Replace in Files.
  - Rust's new compiler problems before a save (see [Languages](#languages)).
  - A compiler's suggestion whose old place is past the end of the shortened text.
  - The preview says nothing of other files that an action changes, as in IntelliJ.
  - An action's submenu (settings of an intention, assigning a shortcut, a banner's other links), actions for the whole file.
- **Checked:** the popup's row, with and without documentation, the hovered link, the ⋮ menu and the list
  against the reference with the same made-up fixes: the same places, sizes and pixels but for text
  smoothing, dark, and the row in light; the list with a banner's link, in light. With rust-analyzer: importing, generating a function, making
  a module's file, moving a module to `mod.rs`, implementing members (a snippet), extracting a variable,
  undo.
  The bulb: its places, hovered, with its list, by a click and by ⌥⏎. The preview, dark and light: words
  and lines changed, added and removed, several places, a long one scrolled, F1 with and without one.
- **Not checked:** the bulb with folded or wrapped lines and while scrolling; the preview cut at the
  screen's edges and to the list's left, wrapped lines in it (the screen was asleep); the list in light
  against the reference, a fix too long for the popup, a list near the screen's bottom, a server's command, Windows and Linux.

#### Rename, Reformat Code and Optimize Imports

`refactoring.rs` in `jolt-lsp` and `jolt-workbench`, `editor/renaming.rs` in `jolt-editor`, ported from
`LspRenameHandler`, `InplaceRefactoring`, `TemplateState`, `LspOnTypeFormatting` and `LspRefactoringCodeActions`;
`refactor_this.rs` in `jolt-workbench` from `RefactoringQuickListPopupAction`; `layout_code.rs` and `layout_code/` there from
`ReformatCodeAction`, `FileInEditorProcessor`, `AbstractLayoutCodeProcessor`, `LayoutCodeDialog`, `LayoutProjectCodeDialog` and
`LspFormattingService`; `progress_dialog.rs` in `jolt-ui` from `ProgressDialogUI` and `GlassPaneDialogWrapperPeer`.

- **Works:**
  - Rename (⇧F6, the Refactor menu and the editor's menu): the new name is typed over the old one, in a box.
    The name's other places in the file are tinted and follow what is typed.
  - Enter and Tab rename, in all files that use the name, as one step to undo. Escape first drops the
    selection, then puts the old name back; Undo does that at once.
  - An edit elsewhere ends it and leaves what was typed, as one step to undo.
  - What the server says against a name or place shows in a hint above the caret.
  - Reformat Code (⌥⌘L, the Code menu): the selected text, else the whole file, with the file's own indent size, as one step to
    undo.
  - Reformat File… (⌥⇧⌘L, the Code menu): a dialog asks what to reformat (changes that aren't committed, the selected text, the
    whole file) and whether to optimize imports and clean up the code, too. Tooltips say why a choice is disabled.
  - Reformat Code then does to other files what the dialog was last told, except for the cleanup.
  - A hint under the caret says how many lines changed, and has a link to the dialog. With the caret out of view, it is at the
    view's top or bottom.
  - Formatting while typing (`LspOnTypeFormatting.kt`), where a language's plugin asks for it. For Rust: `=` in
    `let a = 1` adds the missing `;`, and a line that starts with `.` is indented. Undo takes back only that.
  - Optimize Imports (⌃⌥O, the Code menu), where the server organizes imports (gopls does): unused ones go,
    missing ones come, the rest is sorted. A hint says whether anything changed.
  - Reformat Code and Optimize Imports for files, a folder or the whole project, from the Project view, the navigation bar, the
    Commit window and other views with files. A dialog asks what to do for folders: subfolders, only changes, a scope, file masks,
    imports and cleanup.
  - A panel in the middle of the window then shows how far it is, and nothing else can be used. It can be cancelled; what is done
    by then stays. All of it is one step to undo. A notification names files that couldn't be done.
  - Introduce Variable (⌥⌘V), Constant (⌥⌘C) and Field (⌥⌘F), Extract Method (⌥⌘M) and Inline (⌥⌘N), for the selection or
    what is at the caret. If the server offers several, a list asks which; if none, a hint says so.
  - What was extracted can be given its name at once, as in Rename, also when chosen with ⌥⏎ (rust-analyzer).
  - Refactor This (⌃T): what can be done, in a list numbered from 1. The Refactor menus hide what no server offers.
  - Copy File (F5) and Move File (F6) from the editor.
  - Renaming or moving a file or folder (Project view, editor) also changes what refers to it, as the server
    knows it (`workspace/willRenameFiles`), as one step to undo with the rename. rust-analyzer does it for
    renames (`mod`, `use`, paths), not for moves to another folder; gopls doesn't. After 1 s without an answer,
    only the file is renamed.
  - They are disabled where no server can do them, and with several carets. A slow answer shows as a process
    that can be cancelled.
- **Missing:**
  - The Rename dialog (⇧F6 twice), suggested names, and the options next to the name (comments, texts).
  - Renaming a file from the name of what is in it.
  - Servers that ask to be told of renames only after they have started (dynamic registration).
  - Reformatting on paste.
  - The dialog's "Rearrange code" and "Do not keep line breaks": servers have neither.
  - "Formatting is disabled for …", for files that the settings leave out.
  - Optimize Imports in Rust: rust-analyzer doesn't offer it. On paste for any language.
  - The folder dialog's "..." beside the scope.
  - Introduce Parameter, Change Signature, Move for symbols, Safe Delete: servers have no common way for them.
  - A name for what gopls extracts: it stays `newVar` or `newMethod` until renamed.
  - "{server} is starting" when Extract or Inline is used too early: they are disabled until then.
  - Undoing an extraction takes a step more if it was given a name.
- **Differs:**
  - The name's other places follow the typing, as IntelliJ does for Java. For language servers it changes
    only the one typed in. If the server is slow to tell them (over .5 s), Jolt does that too.
  - Asking the server doesn't block the window as IntelliJ's modal progress does: typing before the box
    shows goes into the text, and no name is asked for.
  - Where a server can't format a part of a file (rust-analyzer, gopls), the whole text is formatted, and only the changes in the
    lines wanted are made. IntelliJ does nothing then.
  - The hint shows after a language server's formatting, too; IntelliJ has it only for its own formatters.
  - The folder dialog's boxes always count. IntelliJ takes subfolders even when told not to, and leaves out the cleanup, or "only
    changes" for imports, on a whole project.
  - "Code cleanup" is disabled where no server can do it. It and the imports come before the format.
  - For Go, Extract Method offers methods too, and Introduce Variable all places of the expression. IntelliJ asks only for
    functions and for the one place.
- **Checked:**
  - The box and the tints pixel by pixel against IntelliJ's rename of a Java variable, before and after
    typing: they differ only in text smoothing.
  - With rust-analyzer: in one file and across two, undo, Escape, an edit elsewhere, a bad name, an empty
    name, a keyword; 2,000 uses of a name; with gopls: each of the three, and undo; the file open in two editors side by side.
  - Extract and Inline: with rust-analyzer each but Field, with the name typed, and undo; with gopls Extract Method on a method.
    The list that asks which, and Refactor This, pixel by pixel against IntelliJ's (light).
  - The Reformat File dialog against IntelliJ's for a Java file (light): the same but for the boxes that Jolt doesn't have. The
    radio buttons' keys. The hint, also with the caret out of view. Each scope with rust-analyzer; selections with gopls; imports
    and cleanup with Ruff; undo.
  - Folders: the dialogs and the progress panel against IntelliJ's (light), and the Project view's menu. Runs with
    rust-analyzer, gopls and Ruff: each option, masks, scopes, broken files, read-only files, servers that aren't installed, safe
    mode, cancelling, undo and redo, 600 files (1.5 s).
- **Not checked:** renaming in dark themes, a name on a wrapped or folded line, Extract and Inline with Python; the Reformat
  dialogs' window edges on screen; the panel while a server still starts.

#### Actions on save

`actions_on_save.rs` in `jolt-workbench` and `jolt-settings`, and the settings page `pages/actions_on_save.rs`, ported from
`ActionsOnSaveFileDocumentManagerListener`, `FormatOnSaveAction` and `ActionsOnSaveConfigurable`.

- **Works:**
  - Settings > Tools > Actions on Save: Reformat code, Optimize imports and Run code cleanup, for each project. All are off
    at first.
  - Reformat code and Optimize imports for all file types or chosen ones. The list has those that a server can do it for.
  - Reformat code for the whole file or, with Git, only the lines that differ from the last commit.
  - They run after Save All, when another application is used and when saving idle files, for all files that weren't saved, in a
    tab or not. The file is saved as it is, then changed and saved again.
  - All of it is one step to undo, and the caret stays at its text.
  - Typing before the server has answered stops the rest for that file; nothing typed is lost.
  - A slow server shows as a process that can be cancelled.
  - Files outside the project and excluded ones are only saved.
- **Per language:** Go: imports and format. Python with Ruff: all three. Rust: format; rust-analyzer has no imports or cleanup.
- **Missing:**
  - Rearrange code, Update copyright notice and Build project, and a profile for the cleanup: Jolt has none of them yet.
  - "Configure scope..." and "Configure inspections..." lead to pages that are still empty.
- **Differs:**
  - Imports and cleanup come before the format; IntelliJ formats first. Servers don't format what they change.
  - IntelliJ leaves files with syntax errors alone. Jolt leaves that to the server; rust-analyzer and gopls refuse them.
  - "Changed lines" formats the file and keeps the changes in those lines, so it works with servers that can't format a part.
- **Checked:**
  - The page against the reference, light and dark, at two sizes: rows hovered, links hovered, boxes on and focused, no
    types chosen, the list of lines, the popup of types. Only text smoothing differs.
  - In Jolt: Apply, Revert changes, OK, choosing types by mouse and keys, the links, Back.
  - Saving with rust-analyzer, gopls, and ty with Ruff: undo and redo, two files at once, broken Rust and Go, an excluded file, a
    project without Git, idle saving, typing right after saving.
- **Not checked:** the popups' edges on screen, cancelling a slow server, switching to another application, files outside the
  project, Windows and Linux.

#### Quick Documentation

`documentation_popup.rs` in `jolt-workbench`, ported from `DocumentationManager` and `DocumentationPopupUI`.

- **Works:**
  - F1, ⌃J and View | Quick Documentation: the server's documentation of what is at the caret, in a popup under its line, or
    over it where there is no room. It says so if there is none, or if the server is slow.
  - Dragging it beside its text moves it, dragging its edges resizes it. The size is kept; Restore Size forgets it.
  - ↑, ↓, Page Up, Page Down, ⌃Home and ⌃End scroll it, Home and End go to the first and last line; Escape and a click elsewhere
    close it.
  - Tab and ⇧Tab go round its links, with a dotted line around the one chosen, and scroll to it. Enter opens it.
  - The mouse over a link underlines all of it, also from the icon after one that opens in the browser.
  - A drag on its text selects, also over several paragraphs and cells, and ⌘C and ⌘A copy and select all of it.
  - The ⋮ menu, here and in the popup shown on hover: Show on Mouse Move, Adjust Font Size…, Restore Size. Beside
    completion's list also Show Automatically During Completion. Both switches leave the menu open, and the list too.
  - The font size (`documentation_font_size.rs` in `jolt-ui`), one for all documentation, and saved: a slider in a small popup, or
    ⌘ (Ctrl elsewhere) with the wheel where the editor's size changes with it. Gaps, icons and list marks grow with it, and the
    popup changes its size. It also grows with the interface's font.
  - A right click: Copy Quick Doc with something selected, Back and Forward. The ⋮ menu has them too. In all popups with documentation.
  - A middle click with ⌃ (Alt elsewhere) in the editor shows the documentation of what is there.
  - F1 in Search Everywhere: beside it (right, left or under it, where there is room), and it follows the selected result. F1 again
    gives it the focus, Escape in it or in the search closes it. A file and text in it show `file_documentation.rs`: the path, the
    VCS status in its color, the size, type and dates, and the project's name. A folder has none; an action doesn't open it.
  - Jump to Source there: the pencil in the corner, the menu of a right click, F4 and ⌘↓. It opens the result.
- **Missing:** opening the tool window (F1 again, and Show Documentation Popup First); F1 in the Project tree and in other lists
  (`HintUpdateSupply`); "Scope:" of a file with a scope's color; the module's own name (Jolt has none, the project's folder shows).
- **Differs:**
  - A symbol in Search Everywhere shows its server's documentation, asked for at its name. IntelliJ shows none for what comes from
    language servers.
  - Copied text leaves out the icons after links, for which IntelliJ copies a space.
  - Code with tabs can be 2 px narrower.
- **Checked** against the reference, light: the pixels and sizes of a short, a long and an empty one and one with tabs, one
  made narrower, the menu with and without Restore Size and its place, each key, where a drag moves it. With gopls.
  Dark: the short one. A slow answer, made up: "Fetching Documentation…", then the documentation. In both themes: links chosen by
  Tab (one, one over two lines, one with code in it, one in a table) and a selection over paragraphs, a list, a table and code; where
  each key scrolls to; where a press counts as one on the text. With rust-analyzer. The pixels at the font sizes 10, 18 and 24, with
  headings, a rule, a quote, lists, a table and code, and the slider's. In Jolt: the slider and the wheel, here and in the popup shown
  on hover, Escape, the size after a restart. Both menus, dark, with and without a selection: entries, place and pixels. The middle click.
  In Search Everywhere: a file with a short and a long path, a modified, an added and an unversioned one, a folder, the pencil with
  the mouse on it and its tooltip, the ⋮ menu, all dark; a modified file, light: only letter edges differ. The size of ⋮'s tooltip.
  Escape in the search. In Jolt: following the selection, F1 twice, Escape in it, no result left, resizing the search, a symbol of
  rust-analyzer, each way to the source. The ⋮ menu beside completion's list, dark: its place, size, entries and pixels, and which
  popup each Escape closes.
- **Not checked:** beside Search Everywhere on a screen, where it goes to the right or left (by a test only), and a click from it to
  another window; a press elsewhere while the slider has the focus, with a real mouse; its edges on the screen; a real mouse in its text; opening a link by Enter in the browser itself.

#### Quick Definition

`quick_definition.rs` in `jolt-workbench`, ported from `ImplementationViewComponent` and `ImplementationPopupManager`.

- **Works:**
  - ⌥Space, ⌘Y and View | Quick Definition: the source of what is at the caret in a popup, with what implements or overrides
    it. View | Quick Type Definition: the source of its type.
  - With several, a list at the top, ← and →, and the arrows beside "1/3" go through them.
  - Doc comments before a declaration are left out, attributes are kept.
  - ⏎ and ⌘↓ go to the source; the ⋮ menu does too, or opens all of them in the Find tool window.
  - Tab goes to the text, where the caret moves and text can be selected and copied.
  - It drags by its header and resizes by its edges, and keeps its size. Escape and a click elsewhere close it.
- **Missing:** the right-click menu and ⌘-click in the text; pictures and other files that aren't text.
- **Differs:**
  - The declarations come from the server, the ones in the project first. rust-analyzer counts a struct's `impl` blocks as
    implementations, so a struct shows those too.
  - The place's name is the symbol it is in, with its file; IntelliJ shows the class with its icon and package.
- **Checked** against the reference, light and dark: the header with several declarations, the buttons, the list and the ⋮ menu. With
  rust-analyzer: a trait's method, a struct, a variable, a module, the standard library. With gopls: a method, a variable.
- **Not checked:** its edges on the screen, Python, long lists of implementations, very narrow.

#### Errors in the editor

`editor/diagnostics.rs`, `editor/inspection_popup.rs`, `editor/stripe_hover.rs` and `editor/hover_popup.rs` in `jolt-editor`, `diagnostics.rs` in
`jolt-workbench`, `text_effect.rs`, `highlight_hover_popup.rs` and `documentation_pane.rs` in `jolt-ui`.

- **Works:**
  - Errors, warnings and weak warnings with the color scheme's effects, text colors and backgrounds;
    unused code in gray, deprecated code struck through; an error at a line's end shows after it.
  - Marks in the error stripe, for the severities that the scheme gives a stripe color.
  - The widget's counts and its Previous and Next buttons; its icon alone while the caret is under it.
  - The widget's popup when hovering it: the counts, which problems the file shows (None, Syntax, All
    Problems, kept per file), and its menu: what F2 goes through, Compact View. A click on the widget
    shows or hides the file's problems in the Problems tool window.
  - The stripe under the mouse: the marks' problems in a popup, a preview of lines out of view with
    their problems (300 ms, at once with ⌥), which the wheel moves; a click goes to the mark or the
    preview's lines. Its menu: what F2 goes through, the file's level, "Show code lens on scrollbar
    hover" (also in Settings > Editor > General > Appearance).
  - Next Highlighted Error (F2) and Previous Highlighted Error (⇧F2): errors first, round the end.
  - Problems follow edits at once, until the server answers; all of a file's editors show them.
  - The message in a popup: when hovering a problem, going to one, and by Error Description (⌃F1).
    Several problems at one place, links; it stays while the mouse moves to it or after a press in it,
    and closes on keys, scrolling, presses elsewhere and another window taking the focus.
  - The server's documentation under the message, or on its own when hovering code without a problem:
    the definition, Markdown (headings, lists, quotes, tables, code, links) with colored code, scrolled
    with the wheel when it is long. A press in it brings it the focus: its text can be selected and copied, Tab goes through
    its links, the arrows scroll, Escape closes it and leaves the caret where it was. The documentation beside completion's
    list too, where Escape closes only that.
- **Differs, on purpose:** Syntax shows a server's errors only, where IntelliJ's LSP support shows
  everything. A long message wraps at 500 px, not 950 (see `docs/fork-candidates.md`).
  Documentation's code has tree-sitter's colors, so a long signature can be a few pixels wider.
  rust-analyzer's documentation has the symbol's path on a small gray line above its signature, where
  IntelliJ would show both in boxes. clangd's is put in that order too: what the symbol is in, its signature, then the text,
  without the lines that repeat the signature. Doxygen's commands look as TypeScript's server writes its own.
- **Differs:**
  - No "Fetching..." when the server is slow: documentation on its own shows once it is there, and a
    message shows without it after 0.3 s.
  - Another word in the same problem opens the popup anew, where IntelliJ changes it in place.
  - A code block in a list stays in its item, where IntelliJ moves it out. HTML tags are left out.
  - The columns of a table that is too wide shrink a little differently.
- **Missing:**
  - What IntelliJ's own languages (Java) add to the popup, to be filled from the server:
    - A mismatched type as a table, "Required type" and "Provided".
    - An inspection's description (Show Inspection Description in the ⋮ menu is disabled).
  - Moving and resizing the popup.
  - Documentation: the tool window, links to other symbols with Back and Forward,
    images.
  - Configure Inspections in the widget's menu; its popup has no progress bars.
  - A hint when there is nothing to go to; the pale counts while a server is working.
  - Typos (IntelliJ's spelling checker).
- **Checked:** against the reference with the same made-up problems, dark and light: waves,
  strikeouts, backgrounds, stripe marks, widget at rest, hovered and pressed, F2 with and without
  errors, scrolling to a far one. The wave was also compared on the screen, as the inspection port's
  `vcapture` repeats its last row. With rust-analyzer: errors appear, move and go. The popup's place,
  size and pixels, dark and light; most ways it closes or stays; over the line near the screen's
  bottom. The widget's popup, its menu and levels, dark and light, and "OFF".
  The stripe's preview (top, middle and bottom of the file, with a message), its tooltip, menu and
  level list, and clicks on a mark and a preview. Documentation: the same Markdown in both, dark and light, alone and under a message, long,
  scrolled, on the screen; then rust-analyzer's own. In Jolt with a real mouse and keyboard on macOS: a press in the documentation,
  selecting and copying all of it, Tab to a link, Escape.
- **Not checked:** the stripe with folded or soft-wrapped lines, and dragging its thumb over marks;
  the widget popup's shadow on the screen, and its submenu at the screen's edge; other
  color schemes (High contrast's bold lines, dotted lines), 1x screens, the
  small icon's place against the reference, split editors; following a popup's link, closing it as
  another window takes the focus, its place at the screen's right edge.

#### Problems tool window

`problems_view.rs`, `problems_view/model.rs` and `workbench/problems.rs` in `jolt-workbench`.

- **Works:**
  - The File tab lists the selected editor's problems, the Project Errors tab the errors that the servers
    found in any file, open or not. The tabs show how many; the stripe's icon has a red dot while the
    project has errors.
  - View Options: hiding severities, sorting by severity and by name. Kept per project.
  - Double click, Enter and Jump to Source (⌘↓) go to a problem. Open Files with Single Click, Enable
    Preview Tab and Open Editor Preview (beside the list, with the problems marked) follow the selection.
  - Show Quick-Fixes: the bulb in the toolbar, ⌥⏎ or the context menu list the selected problem's fixes.
  - Copy Problem Description (⌘C, several rows too), Expand All, Collapse All, speed search.
  - The selection stays on its problem while text moves, and goes to the file when the problem is gone.
    F2 in the editor selects the problem's row.
- **Differs:**
  - Project Errors has only what servers report without a file being opened: with rust-analyzer, what
    `cargo check` finds.
  - Its empty text has no Build Project and Inspect Code links, as Jolt has neither.
- **Missing:**
  - Group by Inspection (marked: servers' problems belong to no inspection), Group Tabs (marked).
  - The Server Problem and Other severities can be hidden, but no server's problem has one of them.
  - A row's tooltip with the whole of a message of several lines.
  - Quick fixes in the Project Errors tab, as in IntelliJ, which offers them for the File tab only.
  - Vulnerable Dependencies and other plugins' tabs.
- **Checked:** against the reference with the same made-up problems, dark and light: the rows, a selected
  row, the tabs and counters, the toolbar, the preview and its divider, the options, context and gear
  menus, the empty texts, docked at the right with the preview (light). With rust-analyzer: errors coming and going while typing, both tabs, the fixes
  chosen and undone, F2, the widget's click.
- **Not checked:** several files selected with the preview, the popups' shadows on the screen, Windows and
  Linux.

#### Syntax highlighting

- **Works:**
  - Rust, C, C++, C#, Python, JavaScript, TypeScript, TSX, Go, Java, JSON, TOML, YAML, HTML, XML,
    CSS, shell, Ruby, PHP and Markdown, by file name or extension.
  - Scripts and styles in HTML; inline text, HTML, front matter and code fences in Markdown.
  - In the editor, sticky lines, soft wrapped and folded text, Find in Files' preview, and both
    sides of a diff (a text without a path takes the other side's language).
  - With a language server, colors by what names are (`editor/semantic.rs`, `semantic_colors.rs`): fields, enum
    members, constants, type parameters, derives, declared functions; variables that change are underlined.
    Asked for .3 s after an edit, for the files shown; until then the colors follow the text.
  - Follows typing and undo at once; a large file shows its colors once parsed in the background.
  - HTML, JSON, Markdown, Python, shell, TOML, XML and YAML by their own color scheme keys, the ones on the
    [Color Scheme pages](#color-scheme-pages).
  - All effects: underlines (plain, bold, dotted, waved), strikeout, frames, faded text. Backgrounds of Markdown's fences, quotes
    and code spans, of here documents, and of tags in HTML, XML and JSX, reach as far as in IntelliJ.
  - Shell files are indented by 2 columns, as in IntelliJ.
- **Checked:** dark and light themes, eleven languages by eye, typing and undo, soft wraps, the
  preview, a clipboard diff. HTML, JSON, Markdown, shell, TOML, XML and YAML samples against the reference, dark; XML, YAML, JSON
  and HTML also light. Speed in a release build: an edit to 169 KB takes 0.2 ms to parse, to
  1.7 MB 1 ms.
- **Differs, on purpose:** which parts get which color is Jolt's choice (see
  `docs/architecture.md`), and need not match IntelliJ's. For language servers, IntelliJ also colors calls
  as declarations, and leaves structures, type parameters, constants and changing variables plain. Better here than there:
  - Shell: `>` and `<` as redirections, `!=` and `=` in tests as conditions; variables and commands within here documents colored;
    `$a` after `!` in `[[` as a variable.
  - TOML: booleans and dates have colors, and quoted keys those of keys. YAML: numbers, booleans and null have colors.
  - HTML: elements with a `-` in their name use the custom tag's key. Java: annotations and constants without knowing the JDK.
  - XML: names of instructions as those of tags, and the attributes in `<?xml-stylesheet ?>`; a tag's background is whole also
    before the `>` of an end tag.
- **Not checked:** fences, quotes and here documents that are folded, wrapped, scrolled sideways or split; backgrounds in
  Classic Light.
- **Missing:**
  - Kotlin (its grammar crate has no rules), SQL, Swift, Dockerfile, SCSS and others.
  - XML: problems with schemas and namespaces, which IntelliJ colors red. Typing `</` where nothing fits it takes the colors from
    what follows until it is finished.
  - A key's own font (Font on the Color Scheme pages).
  - Backgrounds of scripts and styles in HTML (`INJECTED_LANGUAGE_FRAGMENT`); tags such as `{@link}` in doc comments; the format
    after `:` in Python's f-strings; commands in backquotes within here documents; `${A_${B}}` in shell.
  - Markdown: footnotes, citations, definition lists and `==marked==` text, which the grammar doesn't know.
  - Names' colors from servers outside editors (previews, diffs' other side, Find in Files), and asking for
    changes only (`semanticTokens/full/delta`).
  - After reformatting or undoing a large change, names there show the syntax's colors until the server answers.
  - Keywords in Rust macros' arguments; embedded languages in PHP, JavaScript and C#.
  - Files without a known name by their `#!` line; choosing a language by hand.
  - The old lines in the changed lines popup, and Find in Files' result rows.

### Version control

| Feature | What it is | Status |
|---|---|---|
| [Diff](#diff) | File, folder, clipboard, selection and VCS comparison | Partial |
| [Annotate](#annotate) | Blame in the editor gutter | Partial |
| [Gutter change markers](#gutter-change-markers) | Changed-line markers and rollback in the gutter | Partial |
| Merge conflicts | Three-way merge tool | Todo (merges and rebases stop at conflicts) |
| Changelists and shelf | Grouping and setting aside changes | Todo |
| Patches | Creating and applying patches | Todo |
| [File history](#file-history) | A file's commits | Partial |
| Local History | Revision browser and rollback of local changes | Todo (deferred; may become agent checkpoints) |

#### Diff

- **Works:**
  - The side-by-side viewer, a port of `SimpleDiffViewer`: an editor per side (the left mirrored),
    changes from `jolt-diff`, line and word highlights, gutter markers, the `DiffSplitter` divider
    with its curves, and each side's title.
  - Error stripes mark the changes; each editor's status icon.
  - Sides scroll together; the divider drags; the wheel over it scrolls the right side.
  - A side showing an open file's document follows it and can be edited; gutter arrows copy a
    change to an editable side (one undo step).
  - A side can show a part of a document (a change's range, the selection compared with the clipboard): edits go both ways,
    its lines have the file's numbers, Undo is the file's. Once its text is deleted it says "Invalid selection range".
  - Previous and Next Difference by the current side's caret, going on to the next file on a second
    press, from its first or last change, as a hint says after the first press. A setting turns that off: then both hide where
    there is nothing to go to. The viewer opens at its first change.
  - Keys: F7 and ⇧F7 for differences (F7 in the changed files of the Commit window,
    the log and the Changes window opens the comparison), ⌃⇧→ and ⌃⇧← for files, F4 and ⌘↓ for Jump
    to Source, ⌃⇧Tab to the other side, ⌃⌘→ and ⌃⌘← to copy the changes at the carets or in the selection. Appending them and
    going to the other side at the same line have no key of their own, as in IntelliJ.
  - The arrows' tooltips with the shortcut; with Control held they append the text instead of replacing it.
  - Undo and Redo from the side that can't be edited, and the main menu's state for the focused side.
  - Jump to Source from either side, also from a revision: the same line in the file as it is now, and the same column. A click on a
    line number with ⌘ or the middle button goes to that line. From a comparison over a dialog both close.
  - A file opens again where it was left, with the side that had the focus.
  - An added or deleted file shows alone, over the whole width (`SimpleOnesideDiffViewer`).
  - A changed file in the Commit window is compared within the ranges the gutter marks: a check box per range, and a bar along
    one that has unchanged lines in it.
  - Those boxes, the title's, and one at the line under the mouse choose what the commit takes, down to single lines
    (`diff_viewer/inclusion.rs`, `partial_changes.rs`). Also from the menus: Include and Exclude lines, or whole changes. Lines
    chosen one by one split a change; what is left out is paler.
  - A title without room ends in dots, and its path loses folders in the middle (`CopyableLabel` in `jolt-ui`). Both can be selected
    and copied. A revision's tooltip tells its commit (`revision_tooltips.rs`).
  - The titles name both sides' line separators or encodings where they differ, and the banner over equal texts says that only
    these do (`diff_viewer/content_formats.rs`). The labels follow a conversion.
  - After a commit the open comparison goes on from the new one.
  - Comparisons have their own settings for white space, line numbers, gutter icons, indent guides and soft wraps, not the editor's.
  - The header (`DiffHeaderToolbarPanel`) with its tooltips: Previous/Next Difference, Jump to
    Source, Compare Previous/Next File, the commit inclusion count; narrow, it hides actions behind
    the expand icon.
  - Each comparison opens in a tab of its own after the current one, named by its request.
  - Diff previews (`EditorTabDiffPreview`) for the Commit view's changes and the log's changes:
    one tab ("Commit: file", "Repository Diff: file"), opened by double click, Enter or Show Diff,
    following the tree's selection; Escape closes it and returns focus to the tree. The tree follows Compare Previous/Next File,
    and a refresh keeps the shown file and the selected ones.
  - Show Diff from the Commit window, staging area, Git log, Git submenu, and the Push and Rollback
    dialogs: there in a modal window over the dialog, which remembers its size and closes with Escape.
  - The side of a file on disk can be edited, whether or not the file is open in a tab.
  - The staged side can be edited too (`editor_area/staged_documents.rs`). Its arrows stage or unstage a single change, which is one
    step to undo from either side, after a question. Saving it stages the text.
  - Text that isn't saved yet counts in the staging area's trees, and is saved before it is staged, unstaged or committed.
  - The Git submenu's Show Diff compares a file with the last commit that changed it, under its old
    name if it was renamed since. It starts at the caret's line of the file's open editor, else at the
    first change.
  - Banners for equal contents and for files too big to compare, each with Hide.
  - The left side's text runs on under its scroll bar when scrolled sideways.
  - The context menus of both sides and their gutters (`clipboard_diff/menus.rs`): copying the selected changes to the other side,
    staging them, Compare with Clipboard, Annotate, and the view options.
  - Comparisons have view options of their own, kept between runs: white space, line numbers, indent guides, gutter icons, soft
    wraps. Synchronize Scrolling can be switched off for the comparison shown.
  - The settings button's popup (`clipboard_diff/settings_popup.rs`), and ⇧⌘D's in the middle of the comparison: what is ignored (white
    space at the ends, all of it, empty lines too), and what is marked (lines, words, split changes, characters, nothing). What is
    ignored counts for all comparisons; what is marked for one, and for those opened after it.
  - The comparison stays as it is, with its selection, when the file is included in the commit or its diff is asked for again.
  - ⇧⌘D's popup has only what can be chosen now, so not Synchronize Scrolling while changes are aligned.
  - Collapse Unchanged Fragments (`diff_viewer/folding.rs`), from the header, the menus and the popups: what is far from any change
    folds into a wavy line across both sides, one level more or less with each click on it, ⌘+ and ⌘-. Settings say how many lines
    stay around a change. What was unfolded stays so for the file, and the part with the caret isn't folded.
  - The settings are kept apart for the log's comparison, the file histories' and all others (`DiffPlace`), but for aligned changes.
    The first two collapse unchanged fragments from the start.
  - Align Changes (`diff_viewer/aligning.rs`, `editor/line_gaps.rs` in `jolt-editor`), from the popups and the menus: empty rows keep
    equal lines beside each other, in the color of what was added or deleted there. The sides then scroll as one. Off by default,
    kept between runs.
- **Checked:** aligned changes against the reference, light and dark: 16 files, at the top and scrolled; wrapped lines, also where the
  sides wrap differently; collapsed fragments; split changes; a narrow window; a change at the text's end; clicks, moves, selections
  and typing at the empty rows, with undo; an arrow and its undo; next and previous difference; switched on and off at six places
  from either side; both rows of the settings popup.
- **Checked:** leaving changes and lines out of a commit against the reference, light and dark: each box clicked and hovered, the
  bars' tooltip and click on both sides, 12 menus and their entries, typing beside, in and away from ticked changes; changes aligned
  and not, collapsed fragments, white space ignored, a scrolled text. Titles and banners of six files that differ in line
  separators, byte order mark or both. In Jolt only: the actions by their ids.
- **Not checked:** Go to Line while aligned; the same boxes over a dialog; a shortcut in a box's tooltip; the labels in dark.
- **Checked:** collapsed fragments against the reference, light: folded, hovered on each side and between, clicked with each
  button, by the keys and the gutter's arrows; the text shown for a folded part, on both sides; eight scroll positions; typing,
  Enter, Backspace and undo beside them; Next File and back; Show Diff from an unchanged line; the log's comparisons; the menus;
  every number of context lines; a file with one side. Dark: folded, hovered, scrolled. 100,000 lines with 1,000 changes: a click
  or a key takes a fraction of a second in an unoptimized build.
- **Not checked:** the same settings after a restart; a file with one side long enough to fold.
- **Checked:** both popups: entries, places and pixels, one side and two, with the mouse and the keys, and the Appearance step; the one in
  the middle and split changes in dark too. Each
  choice on changed white space, empty lines, words and lines next to each other, in the log's and the Commit window's comparison; the
  next file, a new comparison, and one with one side.
- **Checked:** the four menus' entries, places and pixels: staging on and off; changed, new and deleted files; with and without
  selected changes; included or not; over a dialog; dark. Each option switched there and back, and scrolled. Append and Revert with
  undo. In Jolt only: Compare with Clipboard, with and without a selection.
- **Not checked:** Stage and Unstage chosen from the menu; these menus' shadows on screen.
- **Checked:** the header and the titles in windows from 420 to 1200 points wide, light: short and long titles, with line separators,
  with paths; a revision's tooltip. In Jolt only: selecting in a title.
- **Checked:** the Commit view's diffs (top, scrolled, wide, narrow), the header and its tooltips,
  the previews (tab row, title, status bar, selection moves, both open, Escape). The Git submenu's
  Show Diff, light and dark: a changed, unchanged, renamed, wide and too big file; both banners, Hide
  and its tooltip; the banner going and coming back with an edit and its undoing. Parts: edited there and in the file,
  undone, deleted. Every key in the main window, F7 and ⌃⇧Tab in the window over a dialog; the tooltips; appending; undo and its
  names; the caret after five jumps from both sides, from the Commit window and the log; both hints; the tree through 16 files, and
  after a refresh. In Jolt only: the comparison with the clipboard. A chain of 16 files in light, one after the other: added,
  deleted, renamed, moved, too big and with ranges in parts; stepping on and back by file and by difference.
- **Checked:** line numbers clicked on both sides, in a file with one side that is gone, and over a dialog. The backgrounds of words that
  changed at the same place in lines one below the other, which make one shape with rounded corners.
- **Checked:** the staged side, light: arrows from both sides, with undo and redo, their questions and what is staged after each.
- **Not checked:** leaving a comparison with an unsaved staged side by Next File or by closing its tab; the index changed by
  another program meanwhile; the staged side of a renamed file and in dark; tooltips of its arrows.
- **Not checked:** an added or deleted file that is empty, wide or scrolled, in the window over a dialog, in the staging area and
  in dark; the trees of the staging area and the log following the comparison; tooltips and hints in dark.
- **Differs:** a click on a bar beside the left side's lines ticks their change; IntelliJ takes the line for one of the right
  side, and looks for the click beside where it draws the bar. A file with mixed line ends is compared with them, and its label
  says "Mixed"; IntelliJ names its most frequent ones.
- **Differs:** the divider's curves (antialiasing). After annotating a side with wrapped lines, IntelliJ's stripe marks stay where
  they were until something redraws them. Two pixels of text show in the panel's lower right corner. A renamed file opens with its first change 11 points higher in IntelliJ, as
  if its view were 32 points lower at that moment; the cause isn't known.
- **Missing:**
  - What can't be loaded says "Cannot get content from this revision" (`ErrorDiffRequest`), but without the link that tries again. On
    screen it isn't checked, only by a test.
  - Undoing an arrow doesn't put the caret of the side in use back.
  - With two sides that can be edited, Undo takes back what was typed last in the focused side; IntelliJ what was typed last in both.
  - In those menus (marked): Move to Another Changelist. Show Gutter Icons is kept, but comparisons have no icons yet.
  - In the settings popups (marked): Show Diff in Separate Window, Help and
    the unified viewer. Ignore formatting leaves nothing out, as in IntelliJ for a file whose language has no rule for it.
  - Go to Declaration, usages, intentions, refactorings, live templates, Copy Path and the line separators for the
    focused side; Git > Rollback and Add, and Stretch Editor.
  - The names of the class and method on a collapsed part's wavy line, for which there are breadcrumbs now.
  - With Synchronize Scrolling off, sides scrolled far apart draw slowly if there are hundreds of changes between them.
  - Binary files and images.
  - Go to Changed File popup, unified viewer.
  - Splitting a comparison tab into another group; emptying a preview with no changes left.
  - Files of the Ignored node aren't in the staging area's chain.
  - The folder comparison is a list, not a diff panel.
  - Plain themes' header doesn't follow its height referent.

#### Annotate

- **Works:**
  - Toggling and the gutter. Changed lines have no text, and get it back when the change is undone.
  - In a comparison, for the file on disk and for a commit's side. Next File and back keeps it.
  - The text and its background follow the rows of a wrapped line.
  - A line's tooltip: the commit with its author, date, file and message. The mouse can move into it; its link leads to the log.
  - A click selects the commit in the log, and the file in the commit's details. If the log's filters hide it, a balloon offers
    to reset them.
  - While the mouse is over a line's annotation, what its commit changed in the line is marked.
  - The menu: Close, Show Diff, the columns, their colors and names, Show Diff On Hover, the options, Copy Revision Number.
    The choices are kept.
  - Show Diff opens all that the commit changed, at the line.
  - A middle click or Shift and a click closes the annotations, as does a new commit of the file.
  - Annotate Revision and Annotate Previous Revision open the file as it was after the line's commit, or before it, at that line and
    with its annotations ([Files at a revision](#files-at-a-revision)).
- **Checked:** pixels with the reference, light, with lines added, changed and changed in white space only; typing and undo. Both
  sides of a comparison, scrolled, wrapped (dark too), and after another file. The tooltip, also with the mouse in it; the marks;
  the menu; each column, color and name; Show Diff; the cursor over a mirrored gutter. Tooltip, marks and menu in dark too.
- **Missing:**
  - Links to issues in the tooltip.
  - Show Diff in the comparison dialog; the details of a commit that isn't in the log.

#### File history

`file_history_view.rs` in `jolt-workbench`, `file_history.rs` in `jolt-git`.

- **Works:**
  - Show History, from a file's menus, the main menu, the Commit window's and the staging area's trees; from a commit's file in the
    log and from an annotation, up to that commit. It opens a tab in the Git window; several files share one, or have one each.
  - One or several folders, or the project's: a tab of the log with what the current branch changed there, showing only their
    changes, with the first commit selected. A tab that shows just that already comes to the front.
  - The commits that changed the file, under its earlier names too, with the graph. A stripe tells the names apart; its tooltip and
    a click on it as in the log.
  - The Branch filter, which starts with the current branch. The first commits show before all are read.
  - The columns (Author, Hash, Date), their order and widths, Commit Timestamp, the details, and a preview beside or under the
    table; all kept for each project.
  - A comparison of the selected commit, or of the first and the last of several: in the preview, and in a tab "History: file" by
    Show Diff, a double click or ⌘D.
  - The menu: copying the revision, Cherry-Pick, Get, Show File at Revision, Compare with Local, Show Diff in a New Tab, Annotate,
    Show in Git Log, Revert Commit. Select in Git Log in the toolbar.
  - Typing over the table goes to the commits whose subject, author, date or hash has the text, and marks it (`commit_table/speed_search.rs`).
- **Checked** against the reference, dark: typing, with matches in each column and with none; Up, Down, Backspace, Escape, Page Down.
- **Checked** against the reference: the table, with rows selected, hovered and without the focus; the header; one path and two; the
  details; the preview at both places; the options' popup and the branch filter's; the menu for one and for several commits, by
  entries and size; the lists of tabs. Light and dark, windows from 520 to 1200 points wide. A file deleted on another branch.
- **Checked** against the reference, light: the history of one folder, two, the project's and one without commits; for which selected
  files and folders the menu offers it.
- **Not checked:** folders in links to other folders; a repository inside the project's, whose folders have no history. The background
  of a revision's commits while another branch is chosen, which IntelliJ failed to show; more tabs
  than there is room for; closing a tab by Close Active Tab.
- **Differs:**
  - The comparison is side by side. IntelliJ's is unified at first.
  - With another branch chosen for a revision's history, IntelliJ shows an exception instead of the commits.
- **Missing:**
  - Show History for Selection.
  - Marked: New Tag.
  - Branches filtered by lately aren't kept.

#### Files at a revision

- **Works:**
  - Tabs that show a file as a commit has it, named "lib.rs (6645714d)": from the annotations' menu, and by Open Repository Version
    in the log's changed files.
  - Typing in one says "Failed to make … writable." They can be annotated, split, pinned and searched, and opened again with Back, Recent
    Files and Reopen Closed Tab until Jolt quits.
  - The tabs' names, the frame's title, the status bar, the navigation bar with the file's folder, and the menus of the tab, the text and
    the gutter, without what is only for files on the disk.
- **Checked** against the reference, light: the texts, annotations, titles, status bar, navigation bar with its popup, the menus' entries,
  the line gone to, a changed line's previous revision, two tabs of one revision, and Back and Forward after closing and switching.
- **Missing:**
  - The "Reader Mode" label and what it changes in read-only files.
  - Bookmarks in them; places in them among Recent Locations.
  - Choosing another encoding for one.
  - Annotate and other actions on them in the main menu.
  - The "Retrieving annotations…" task in the status bar.
- **Not checked:** the message when git can't read a file; in dark.

#### Gutter change markers

- **Works:**
  - Added, modified and deleted lines marked against `HEAD` as the document changes (New UI
    markers), also in a renamed file; a marker widens by 3 px while hovered, with a hand as pointer.
  - Markers follow each edit until the text is compared again. Lines deleted at the end of a file are marked under its
    last line.
  - Changes that touch are one block; a folded row with changes in it is marked as modified. A click on several
    changes goes to the first.
  - The popup on click: previous/next change, Rollback Lines, Show Diff, Copy, the old lines, and
    without the staging area the changelists group and "Commit this change".
  - "Commit this change" commits the range alone, with Amend, ⌘⏎ and the message history (⌃M); keeps its message between
    popups and restarts, and grows with its wrapped lines; the result shows in IntelliJ's balloon.
  - The popup is a lightweight hint in the frame and closes as IntelliJ's does.
  - Thin marks in the error stripe.
  - Lines that differ only in white space have a color of their own, also as parts of a larger change.
  - Settings | Version Control | Confirmation turns off the markers, the marks in the error stripe, or that color.
  - The old lines are an editor: syntax colors (the reference has none for Rust there), the changed words marked in
    both texts, and a menu with Copy and Highlight Words.
  - Next, Previous and Show Current Change open the popup under the caret's line.
  - Rollback Lines (⌥⌘Z) and Show Diff for Lines at the carets or for the selected lines. Without a change there, ⌥⌘Z opens
    Git's Rollback dialog.
  - Show Diff compares the range alone, with a line around it, in a tab of its own ("Diff for Range").
  - With git's staging area, marks tell staged, unstaged and partly staged changes apart (`line_status/staged.rs`). The popup has
    Stage and Unstage, and shows the old texts of the index and of `HEAD` where they differ, with their changed words. Rollback
    takes back what isn't staged.
  - Staging from the popup changes the index when files are saved, at once if that begins or ends the file's staged or unstaged
    changes. It is no undo step of the editor.
  - Keys while the popup is open: ⌥⌘A stages, ⌥⌘Z rolls back or, with nothing to roll back, unstages, ⌘D shows the diff, ⌘C copies the
    old lines, ⌃⌥⇧↓ and ⌃⌥⇧↑ go on. The old texts have their menu (Cut, Copy, Paste).
  - Going to a change keeps what is selected. Beside a fold the popup starts where the caret's line does.
- **Checked:** the popup and its tooltips, pixel for pixel; changed words, light and dark; a deletion, light; the menu's
  size and entries; the markers' places and widths, plain, folded and hovered (light); white space changes, dark and light, with
  hover and popup; Rollback Lines at a caret, a selection and for all, and its undoing: text, caret, selection and view; ranges
  at the start, in the middle and at the end of a file, light and dark. With the staging area: all kinds of marks, plain and
  hovered; every popup, the links' tooltips and hand, light and dark; staging, unstaging and rolling back by links and keys, with
  the index and the file compared after each; new, unversioned and removed files; long changes in a low window; folds; a selection.
- **Not checked:** markers in wrapped lines against the reference; Rollback Lines with several carets; the staging area's marks in a
  file with other line separators or encodings; the popup in detached windows.
- **Missing:**
  - Rollback Lines and Show Diff for Lines in the sides of a comparison that can be edited.
  - The changelists group does nothing (no changelists).
  - The outline of changes left out of the commit.
  - Show Diff with the staging area compares two texts, `HEAD` and the file; IntelliJ shows three, with the index between them. There
    is no viewer for three texts yet, so Compare HEAD, Staged and Local Versions is missing too.
  - The Commit view's own commits don't show the commit balloon.

### Environments and remote

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Execution environments (Eel) | One API for processes and files on local, WSL, Docker and remote machines (`platform/eel*`) | Todo | A possible base for Jolt's remote development |
| Docker connection | Talking to Docker through its CLI (`platform/container-engine`) | Todo | The engine only; the Docker UI isn't open source |
| WSL | Projects inside the Windows Subsystem for Linux | Todo | Windows only |
| Remote development utilities | `platform/remoteDev*` | Todo | Only parts are open source; check before porting |

### Run and debug

| Feature | What it is | Status |
|---|---|---|
| Run configurations | Running programs and tasks | Todo |
| Debugger | Breakpoints, stepping and variables | Todo |
| Run Anything | Running a command from a popup | Todo |

### Settings

| Feature | What it is | Status |
|---|---|---|
| [Settings dialog](#settings-dialog) | Settings tree, pages and search | Partial |
| [Updates](#updates) | New versions of Jolt itself | Partial |
| [Color Scheme pages](#color-scheme-pages) | Own color schemes: every color and style | Partial |
| [Keymap page](#keymap-page) | Actions and their shortcuts | Partial |

#### Updates

`crates/jolt-update`, described in [distribution.md](distribution.md).

- **Works:** looking at a signed feed, downloading and checking the package, installing it once Jolt has quit, and opening the
  same projects in the new version. The old version comes back if the new one ends before it shows a window, and doesn't offer that
  one again.
  - The main toolbar's button: a new version, its download, then the restart, which is only ever made by a click. Its popup:
    Download, What's New, Remind Me Later (in three days), Skip This Update and Configure Updates.
  - The update window: the release's notes, the versions, the size and the same choices.
  - Checks once a day, for canary at each start and every few hours too. Check for Updates in the application's menu and on the
    Updates page of the settings, which can also turn the checks off.
  - Notifications without a toolbar, and when a check, a download or an update fails.
  - A window while there is no Jolt (`SwingUpdaterUI`, `crates/jolt/src/update_window.rs`): the versions, a progress bar and what is
    being done. Cancel, the close button and Escape ask first, then the old version opens again; not any more once the new one
    starts. If the update fails, it says why, and the old version opens after that.
  - A Jolt from apt or dnf shows the command that updates it on the settings page.
- **Missing:**
  - A release to install. How one is made is ready ([distribution.md](distribution.md#making-a-release)).
  - Another Jolt of the same install has to be closed by hand first.
  - "Manage ignored updates…" on the settings page: a skipped version can't be brought back.
  - "Show What's New in the editor after an IDE update".
  - The window that shows a check from the settings page while it runs; the check goes on without one.
  - Quotes, tables and rules in the notes look as in documentation, not as in IntelliJ's window.
  - Updates of plugins and the offer of the Toolbox App: Jolt has neither.
- **Differs:** the window looks as Jolt's dialogs do; the updater's in IntelliJ has the system's look, and Escape does nothing in it.
  The bar doesn't tell how much is done, which an installer doesn't say.
- **Checked:** whole updates with a stand-in for Jolt on each system (`tests/installing.rs`). With Jolt itself, installed from its
  packages on each system in CI (`packaging/test_update.py`): an update, and one that doesn't start. On macOS one through the
  update window, with the project and its tabs back afterwards.
- **Checked:** against the reference, at 2x: the button (resting, hovered, downloading, restart, its tooltip) in Islands Dark and
  Light and the light theme with a dark header, and in windows 340 to 1400 wide; the popup and its submenu, which opens and
  closes with the pointer; the window with short and long notes, scrolled, and at its least size; the settings page and the
  window without a new version.
- **Checked:** the window that shows an update, in Islands Dark and Light with each stage, the question, both errors, the keys and at
  a larger size. In whole updates on macOS, Windows 11 and Ubuntu (GNOME on Wayland): the new version opens in front of the other
  windows. Replacing Jolt and starting the new version took 7 seconds on a slow Windows machine, after 45 to 75 before the
  installer unpacked early.
- **Not checked:** the shadows and edges of the popup and the window on screen.

#### Settings dialog

- **Works:** 44 of 68 pages (the Color Scheme pages, Inlay Hints, Live Templates, Postfix Completion, Code Editing, Code Folding, Code
  Completion and its Popup, Smart Keys and its YAML, JSON, Markdown and HTML/CSS, Appearance, System Settings, Editor Appearance, Font, Tabs, Keymap, Git,
  [Commit](#commit), [Confirmation](#new-moved-and-deleted-files), [Log](#log), Default Exclusions, Actions on Save, Diff & Merge,
  [Advanced Settings](#advanced-settings-page)); the rest are empty.
- **The tree:** scrolled, the name of the group at the top stays there, and what goes under it fades. The arrows keep two more rows in
  view past the chosen one, below that name. Checked against the reference: seven places while it scrolls, and 34 steps of the arrows
  down and up.
- **A page's path** ("Settings | Editor | Font"): ⌘C in the tree copies it, and so does "Copy Settings Path" by a right click there or on
  the path above the page. Pasted into the tree it goes to the filter, which finds the page.
- **Its window** stays above the one it was opened from. Without its pin it is a window of its own, which can go behind that one and has a
  minimize button. With the advanced setting "Show settings in a non-modal dialog" off, it is modal and has no pin. Back and Forward go
  through the pages by their buttons, shortcuts and the mouse's side buttons.
  - Differs: on Windows and Linux the pin counts from the next time the dialog opens.
  - Checked against the reference in Islands Light and Dark: the title and the buttons, with the pin on and without it.
  - Not checked: the order of the windows and the minimize button on screen; Linux and Windows.
- **Checked** against the reference in Islands Dark: 39 pages, as they open, and the lower ends of the long ones. They differ in the product's name, in the rows and languages
  of plugins that Jolt doesn't have, and in glyph edges.
- **Missing:**
  - Copy Settings Link in that menu, as Jolt has no links of its own; the path of an option on a page, by a shortcut given to Copy Settings
    Path.
  - Search leaves out Keymap.
  - Appearance: smooth scrolling is saved but not applied; antialiasing not saved; Background
    Image does nothing.
  - Font: the banner that says the color scheme sets the font; `<Font missing: …>` for a font that isn't installed; a
    variant's comparison when its box gets the focus by Tab.
  - Embedded editors have no context menu, except the Font page's preview: the color schemes' previews, the bodies of
    live and postfix templates.
  - Git: an error on a protected branch whose pattern isn't valid (`validateProtectedBranchesPatterns`), and the patterns from GitHub
    in grey after the user's own.
  - Code Folding: the JSON group. HTML colors: the levels of the tag tree. Keymap: the groups Tool Windows, External Tools,
    External Build Systems and Debugger Actions. Actions on Save: Rearrange code, Update copyright, Build project and
    the choice of an inspection profile.
  - Pages that the tree lacks: Gutter Icons, Auto Import, Console, Copyright, Emmet, Language Injections, Natural
    Languages, TextMate Bundles, Passwords.
  - Empty under Version Control: Changelists, Directory Mappings, File Status Colors, Issue Navigation, Shelf.
  - Inlay Hints: only Code vision.
  - Editor Appearance: rendered documentation and focus on the current declaration are left out.
  - System Settings: only the action for running processes, the idle time, saving when switching applications, syncing in the background and when switching
    back work. "How it works" does nothing.
  - A page doesn't scroll to a control that Tab reaches out of sight.
  - Diff & Merge: "Go to the next file after reaching last change" and the context lines work. The history of comparisons and
    the Merge options are marked.
- **Appearance options:**
  - Keep popups open for toggles (`keep_popup.rs`): in menus and toolbar popups by click, Enter, Space, and Left and Right in lists;
    ⌘ click (Ctrl elsewhere) also with the option off. Entries that always close their menu in IntelliJ do so here.
  - Show icons in menu items; drag with ⌥ only (editor tabs, tree rows, tool window headers and stripe buttons); different
    background for tool windows.
  - Checked against the reference: a menu, Search Everywhere's actions and the Keymap page without icons; the backgrounds, dark
    and light. The toggles and drags only in Jolt.
- **Disclosure buttons** (`disclosure_button.rs` in `jolt-ui`), so far only in the gallery; IntelliJ's start page has them:
  - Works: the regular and the small one; an icon before the text and one after it, the arrow or an action in its place; hovering,
    pressing, the focus ring, Space; a text cut to its width.
  - Differs: a press on the button that is let go over its action does nothing; in IntelliJ it runs the action and leaves the button
    looking pressed.
  - Missing: a disabled one. IntelliJ draws its text twice, as Swing's oldest look did, and nothing disables one.
  - Checked against the reference in Islands Light and Dark: 82 pictures without differences.
- **Password fields** (`TextField::password` in `jolt-ui`), so far only in the gallery, as nothing in Jolt asks for a password yet:
  - Works: a dot for each character (an asterisk on Windows and Linux), showing the text instead, "<hidden>" for a stored one, an empty
    text; no copying, cutting or undo; moving by words goes to the ends, a double click selects all.
  - Differs: input methods work, and what they compose shows as dots; IntelliJ turns them off.
  - Missing: macOS's secure input, which keeps other programs from reading what is typed; IntelliJ doesn't turn it on either.
  - Checked against the reference in Islands Light and Dark: 36 pictures without differences but for one pixel of a letter's edge.
- **Expandable fields** (`expandable_field.rs` in `jolt-ui`), for the Git page's protected branches:
  - Works: the button, or its shortcuts (Shift+Enter), opens an area over the field with a line for each part of the text, parts being
    between spaces or semicolons; the collapse button over the scroll bar, the same keys, Escape, Control Enter (passed on to the
    dialog) and a press elsewhere close it, and the field gets the text and the caret; made as wide as a wide field, and cut or opened
    upwards near the screen's bottom. The popup can have a title and a footer (`title`, `footer`), which nothing in Jolt asks for yet.
  - Checked against the reference in Islands Light and Dark: 32 pictures of the field and its popup, which differ only where a caret
    blinks and a scroll bar fades; how 21 texts are taken apart and put together. Not checked: the popup's shadow on screen.
- **Text areas** (`text_area.rs`, `text_rows.rs` in `jolt-ui`), so far only in the crash dialog:
  - Works: a form's and one in the editor's font; long lines cut or wrapped, at words or anywhere; tabs with their stops; error, warning,
    disabled, empty text, without a scroll pane; keys, clicks and the selection by rows; Page Up/Down; Enter starts a new line; Tab types a tab
    and Control Tab goes on.
  - The find fields and all text fields have the same rows: a selection ends a pixel after its text, and tabs show.
  - Checked against the reference in Islands Light and Dark: 46 pictures, in which one glyph edge differs; the breaks of ten texts, the
    keys and the clicks by their numbers. In the app before and after: the find bar and Find in Files. Not checked: bars that take room.
- **Multi-select combo boxes** (`multi_select_combo_box.rs` in `jolt-ui`), so far only in the gallery:
  - Works: the chosen items side by side, each with a cross that takes it out; a press anywhere else in the box opens the list of the
    others; a click, Down, End, Home and the Page keys choose, Enter and Escape close the list, which stays as tall as it was; a set
    width, disabled, other items.
  - Differs: letters typed choose nothing. In IntelliJ they do only if a program gives the box the focus, not once it was clicked.
  - Checked against the reference in Islands Light and Dark: 28 pictures without differences; what 14 keys and the clicks do. Not
    checked: the list on screen, and the look of the row under the mouse in it.
- **Got It tooltips** (`got_it_tooltip.rs` in `jolt-ui`), so far only in the gallery:
  - Works: a text with code, shortcuts (an action's, or how to find it without one), links, icons and bold; a header; an icon or a step's
    number beside them; a picture above; a link, also to the browser, below; the button, a second action, another label, a button that
    stands out; one that goes by itself after a time; all four sides, and another where there is no room; it follows what it points at and
    goes with it; one at a time in all windows, the others wait; Escape in any window, Enter, Space and Tab where it takes the focus;
    the colors for a contrasting background; what it points at shows no tooltip of its own meanwhile.
  - Differs: the next one shows also when the window of the one before it was closed; IntelliJ's then waits until another is shown.
  - Missing: how often each was shown and how often it may (`got.it.tooltip` in the settings), which is left to who shows one; its
    fading in and out, which IntelliJ has off for it as well.
  - Checked against the reference in Islands Light and Dark: 74 pictures without differences but for the edges of letters and of a
    picture's corners; the names of the keys in texts. Not checked: 1x and fractional scales.
- **The gear of a banner over an editor** (`EditorNotificationPanel::gear`), with a menu so far only in the gallery:
  - Works: the gear beside the links and the cross, and its menu, which ends where the gear does.
  - Differs: IntelliJ's menu is 2 points further left in Islands Dark, as it leaves room for a border the window doesn't get.
  - Missing: what the menu offers for a problem in a file: an inspection's options, and Jolt has no settings for inspections.
  - Checked against the reference in Islands Light and Dark: the banners with a gear, with and without a cross; the menu's place.
- **Inline banners** (`inline_banner.rs` in `jolt-ui`), so far only in the gallery:
  - Works: information, with less weight too, success, warnings, errors and neutral ones, and with a lock for what needs another edition
    of a product; a text that wraps, with links that open in the browser; another icon or none; links and buttons under the text; links that don't fit in a menu, "More", as are all but two of more
    than three; buttons at the top right to close it, to configure it and with a list of options, with tooltips and their looks under the
    mouse and once clicked.
  - Checked against the reference in Islands Light and Dark: 46 pictures without differences; where the menu and the list open. Not
    checked: the menu and the list on screen; 1x and fractional scales.
- **Shimmering labels** (`shimmer_label.rs` in `jolt-ui`), so far only in the gallery:
  - Works: a light that passes over the text once a second while what it says goes on, beginning anew each time that starts; an icon
    before it; a text cut off; the usual look when it is over; on Windows and Linux the underlined letter whose key takes the focus to
    the component after the label.
  - Checked against the reference in Islands Light and Dark: 16 pictures with the light at five places without differences but for the
    edges of letters.
- **The simplified look** (`UiSettings::simplified`, `DrawUtil.isSimplifiedUI`), so far only in the gallery ("Save power"):
  - Works: labels don't shimmer, balloons have no shadow, Got It tooltips have a border of another color where the theme says so, the
    caret neither glides nor fades, and the editor scrolls at once.
  - Missing: what turns it on: Power Save Mode, a session over a remote desktop, and the registry's `ui.simplified`.
  - Checked against the reference in Islands Light and Dark: 72 pictures of Got It tooltips and labels, no differences. Not checked
    beside it: the caret and scrolling.
- **Sliding panels** (`sliding_panel.rs` in `jolt-ui`), so far only in the gallery:
  - Works: cards of which one shows, all as large as the largest; one slides in within 0.2 seconds, from the right, the left or by its
    place among them, and tells when it is there; the next, the previous or another one at once; the focus goes on from a card that hides.
  - Differs: a line around it stays while cards slide; in IntelliJ they pass over it.
  - Checked against the reference in Islands Light and Dark: 6 pictures, at rest and part way, without differences; 32 places of the
    cards while they slid; a swipe that interrupts another.
- **Sliders** (`slider.rs` in `jolt-ui`), so far only on the Diff & Merge page:
  - Works: any range, horizontal and vertical; small and large ticks; numbers at the large ticks, or texts of its own; dragging, a press on
    the track, held too; arrows, Page Up/Down, Home and End; only the values at the ticks; the focus ring; disabled. The wheel does
    nothing, as in IntelliJ.
  - The other way round (`Slider::inverted`), with the least value at the right or at the top; the keys turn around with it.
  - Checked against the reference in Islands Light and Dark: 72 pictures, of which only glyph edges differ; the Diff & Merge page before
    and after; which value belongs to a place, a key and a press beside the thumb, both ways round. Not checked: the numbers' font on Linux and Windows.
- **Font page** (`pages/font.rs`, `font_sample.rs` in jolt-editor):
  - Works: the numbers step with ↑ and ↓; an invalid letter spacing has an outline and a tooltip; Restore defaults; each family
    keeps the variants chosen for it; the two links go to their pages.
  - The preview is an editor: its text can be changed and is kept, ⌃B or its menu makes a selection bold, Restore Preview
    Text; what a variant changes blinks.
  - Hovering a variant shows its characters without and with it.
  - Differs: that comparison has the font size on the page, IntelliJ's the one the page opened with. The preview's menu leaves
    out the entries that need a file.
  - Checked against the reference, light: the page at rest, after steps, with an error, with spacing and ligatures and after Restore
    defaults; a variant's popup; both phases of the blinking. Dark: the page at rest. Not checked: the popup's edges on screen.
- **Font lists** (`font_families.rs`):
  - Works: monospaced fonts first, then the others, each drawn in its own font; the two lists' own rules for what is monospaced.
  - Checked against the reference: the Font page, dark and light, normal and compact; the list's rows.
  - Differs: fonts only the Java runtime brings along aren't there, nor the system's hidden ones (names with a dot first), nor
    those gpui can't load.
- **Inlay Hints** (`inlay_hints.rs`, `checkbox_tree.rs`):
  - Checked against the reference, light and dark: both rows' panels, the tree's boxes by click and Space, the divider's
    place. Only the smoothing of the letters differs.
  - Differs, on purpose: clearing Code vision while the lenses in it are already off can be applied; IntelliJ misses the
    change.
  - Not checked: dragging the divider, the narrow dialog.
- **Spinners** (`spinner.rs`):
  - Works: the arrows, held ones again and again; typing, where a text that is no number goes back; the mouse wheel on a
    focused one of whole numbers, by 3; ↑ and ↓ on Linux and Windows, where macOS moves the caret.
  - Differs: a typed number counts at once, not when the field loses the focus.
  - Checked against the reference, light: enabled, disabled and focused, the caret or selection after each input.
  - Not checked: dark, Linux and Windows.
- **Number fields** (`int_text_field.rs`):
  - Works: a red outline for anything but a number in range, the reason over the field with the focus or the mouse on
    it, ↑ and ↓ changing delays by 100, Tab and ⇧Tab through a page.
  - Checked against the reference, light: the outline focused and not, both messages with place and size, the
    arrow keys, the caret after them. Not checked: dark, other pages than Editor Appearance.

- **Value fields** (`value_field.rs`), so far only in the gallery: a whole number in a range, with a default for an empty field
  (`IntegerField`), or several with commas between them, sorted (`CommaSeparatedIntegersField`).
  - Works: a red outline while the text is no such value, but not for an empty number; what is wrong, for the page to say as it is
    applied.
  - Checked against the reference in Islands Light and Dark: 14 pictures, and what 15 texts say.
- **Ports** (`Spinner::port`, `PortField`): up to 65535, and 0 where none may be given. So far only in the gallery.
- **Arguments** (`ExpandableField::inserts_paths`, `path_insertion.rs`, `RawCommandLineEditor`): an expandable field whose context menu, and
  ⌃F or Ctrl+F, put a chosen path in place of the selected text. Any field can have the menu. So far only in the gallery.
  - Not checked: the menu's pixels beside the reference's; it is the same menu as elsewhere.
- **Named colors** (`color_selection.rs`, `ColorSelectionComponent`): buttons for the colors that files can have, and "Custom", which opens
  the color picker. So far only in the gallery.
  - Works: a name shows on the chosen color and under the mouse, the arrow keys go from one to the next, only Space opens the picker.
  - Checked against the reference in Islands Light and Dark: 9 pictures each, hovered and focused too.
- **Check box with a color** (`check_box_with_color.rs`, `CheckBoxWithColorChooser`): a click on its color opens the color dialog while it
  is checked. So far only in the gallery. Checked in the same way: 4 pictures each.
- **Color dialog** (`color_chooser.rs`, `ColorPicker.showDialog`): a wheel, sliders for the brightness and the opacity, fields for RGB, HSB
  and the hexadecimal digits, and the colors chosen before. A color field in a dialog without room for the color picker opens it too.
  - Works: presses and drags on the wheel and the sliders, the wheel of the mouse over a slider, a slider's hint with its value, the
    tooltip of a color chosen before, typing, "Choose" or "Copy", and the format and the last 20 colors kept between runs. Its pipette
    (`DefaultColorPipette`), which takes a color from anywhere on the screen, with a picture of its own.
  - Checked against the reference in Islands Light and Dark: 12 pictures each, both hints and the tooltip; the colors of nine presses; the
    pipette's picture, which only differs at the icon's edges; Escape, Enter and another window's focus while it picks.
  - Checked on a real screen on macOS, as for the color picker's pipette: its picture in place of the pointer, also while that moves fast,
    the color picked, and Escape. On macOS its window covers the display, as one that moves under the pointer brings the arrow back.
  - Not checked: the dialog and the tooltip's place on screen; both pipettes on a real screen on Windows and Linux.

#### Color Scheme pages

Settings | Editor | Color Scheme (`crates/jolt-settings/src/pages/color_scheme`).

- **Works:**
  - Pages: Color Scheme, General, Language Defaults, VCS, HTML, JSON, Markdown, Python, Shell Script, TOML, XML and YAML.
  - Changing an option of a bundled scheme changes a copy kept under the same name; a changed scheme's name is blue.
  - Bold, italic, foreground, background, error stripe, the seven effects, opacity, and "Inherit values from" with its link.
  - The gear's menu: Duplicate, Rename (in the row), Restore Defaults, Delete, Export, Import, with the questions and errors.
  - The sample: every option blinks when it is chosen, a click in the text chooses its option. VCS shows change markers and blame.
  - The color picker with recent colors (`color_picker`) and its pipette, which picks a color from anywhere on the screen (`pipette`).
  - Apply, Cancel, Reset and the question whether to change the theme; schemes are saved as `.icls` files in `colors`.
- **Missing:**
  - Color Scheme Font, Console Font, Console Colors, Debugger, Diff & Merge, Code Review, By Scope, User-Defined File Types, Images,
    and the pages of other languages (Java, Kotlin, Properties, RegExp, EditorConfig, …).
  - Semantic highlighting (rainbow) on Language Defaults and JSON; the font per option (marked).
  - General: Grammar error, Text style suggestion and Typo; the rendered doc comment in the sample. HTML: the tag tree's levels.
  - Exporting as a plugin `.jar`, importing from a `.jar` or an Eclipse file; the file chooser's filter and texts.
  - Options that change nothing yet, as Jolt lacks what they color: TODO defaults, line coverage, read-only fragments, followed links,
    symbols marked for removal, the parts of rendered doc comments, inline refactoring options and inlay buttons.
- **Checked:** against the reference, light and dark: every page's pixels, all rows of the options trees, scrolling, opening with a
  remembered option, inheriting, each effect, the scheme list, the menu's entries, the questions, the picker, compact mode. In Jolt:
  export, import (also broken files), saving, deleting.
- **Differs:**
  - "Export…" and "Import Scheme…" are entries, where IntelliJ has submenus with one or two kinds of file.
  - Sample texts name no products. The TOML page has a sample and option texts of its own.
  - VCS: a removed lines' marker stays whole when its line is scrolled half out; IntelliJ cuts it off.
  - Schemes switched, changed or deleted are always saved; see [fork candidates](fork-candidates.md).
- **Checked** in both apps, in light: the gutter's background and the one in read-only files, with the island's corners.
- **Not checked:** the Python page (the reference has none), the sample's context menu, the search's spotlight, Tab order,
  Windows and Linux.

#### Autosave

`autosave.rs` in `jolt-workbench`.

- **Works:** files are saved when another application is used and, if turned on, once nothing was typed
  or clicked for a while (off, and 15 seconds, as in IntelliJ). Both are in System Settings.
- **Differs, on purpose:** after a save has failed, that file waits for an explicit save or another
  application, where IntelliJ shows the error again at each pause. A text that an input method is still
  composing waits too.
- **Checked:** saving after a pause and not before, problems from `cargo check` showing without an
  explicit save, a file that can't be written; the page's pixels, dark and light.
- **Not checked:** input methods, Windows and Linux.

#### Opening and saving files

`editor_area/{disk,loading,saving}.rs` in `jolt-workbench`, `files.rs` in `jolt-worker`. The project's worker reads and writes the files
(`docs/remote.md`).

- **Works:** a tab opens at once. If the text takes longer than 20 ms, it shows after 300 ms that it is loading. Typing goes on during a
  save, and closing a tab, a project or Jolt waits for it. A file that changed on the disk since it was read isn't overwritten.
- **Missing:** a hint in a dialog or a window that waits for a save on a slow connection; Cancel while a large file is loading.
- **Checked:** typing, saving, the dialogs for conflicts and read-only files, line separators, encodings, closing a changed file and its
  project, a deleted file, a file of 12 MB: the same pixels and contents as before, also with a slow worker.

#### Commands on files

`editor_area/{file_steps,commands,patching}.rs` and `workbench/transfers.rs` in `jolt-workbench`, `file_commands.rs` and `file_copies.rs` in
`jolt-worker`. The project's worker makes the changes and keeps what their undo needs (`docs/remote.md`).

- **Works:** New File and Directory, Rename, Copy, Move, Delete, applying patches, and their undo and redo. The dialogs stay open until the
  worker has checked where files are to go.
- **Missing:** a hint in a dialog that waits for a slow connection; choosing the other folder of Compare Directories on a server.
- **Checked:** each command with its undo in an app built before the change and after it: the same pixels and files, also with a slow
  worker. Applying patches and comparing folders have tests only.

#### Folders and what changes in them

`project_files.rs` in `jolt-workbench`, `folders.rs`, `disk_changes.rs`, `exclusions.rs` and `module_files.rs` in `jolt-worker`. The
project's worker lists folders, watches them and marks what is excluded (`docs/remote.md`).

- **Works:** the Project view with its scopes and options, folders in Bookmarks, the navigation bar's popups, colors of excluded files,
  Mark as Excluded and Cancel Exclusion.
- **Missing:** a "loading…" row in a folder that is read over a slow connection.
- **Checked:** all of it in an app built before the change and after it: the same rows and pixels, also with a slow worker. Files
  that changed in the same millisecond are now sorted by name, as in IntelliJ. Expand All takes 0.4 s for 5,900 rows, as before.

#### Searching through the worker

`find_files/searching.rs` in `jolt-workbench`, `search.rs` in `jolt-worker`. The project's worker searches texts, files and usages and
plans replacements (`docs/remote.md`).

- **Works:** Find and Replace in Files, the Find tool window, Files and Text in Search Everywhere, Show Usages, previews, bookmarks'
  lines, Reformat Code on folders, completion of paths, the names in the Switcher that need their folder.
- **Differs from before:**
  - Files in Search Everywhere are shown 1,000 at a time. Scrolling to the end shows more.
  - Symbols in files that Git ignores are now in the scope Project Files, as in IntelliJ.
  - A replacement that is malformed for one file no longer stops Replace All in the others.
- **Checked:** Find in Files with many usages, scopes and unsaved text, replacing one and all, in the popup and in the Find tool window,
  Search Everywhere's tabs and the Switcher, in an app built before the change and after it: the same pixels and files, also with a slow
  worker. Completion of paths, malformed replacements and the usages popup, without a slow worker. Results take as long as before in
  Jolt's own repository.
- **Not checked** on screen: Reformat Code on folders.

#### Language servers through the worker

`language_servers.rs` in `jolt-workbench` and in `jolt-worker`, `client.rs` and `server.rs` in `jolt-lsp`. The project's worker finds,
installs and runs the servers, and Jolt speaks with them through it (`docs/remote.md`).

- **Works:** all that the servers did before, the notification for one that isn't installed, installing it with progress and Stop, a
  restart after a crash, and the memory of each project's servers on This Mac's home.
- **Differs from before:** the text on the disk of a file with recovered changes is told to the server a moment after the file opens.
- **Missing:** the error output of a server opens as a file of this computer, also for a project on a server.
- **Checked** with rust-analyzer in an app built before the change and after it: problems, completion, documentation, Go to Declaration,
  a file that another program changes, Reformat Code, Rename, the list of servers in the status bar, a crash, and a made-up installer
  that fails, is stopped and works. The same pixels and texts, also with a slow worker. Completion takes 90 ms, as before.
- **Not checked** on screen: other servers, files that a server asks to show, links to files in documents (these have a test).

#### Advanced Settings page

`pages/advanced.rs` in `jolt-settings` (`AdvancedSettingsConfigurable`); the settings are in `advanced_settings.rs` in `jolt-ui`, and what
differs from the defaults is saved under `advanced` in the settings, by IntelliJ's ids.

- **Works:**
  - 39 settings: copying, cutting and pasting without a selection (4), undoing without a stop at the caret's moves, names of special
    characters, tabs drawn as a line or one of two arrows, the zoom indicator, how long lines are wrapped by force, blanks in Extend
    Selection, the margin of the Distraction Free Mode, the size of line numbers, the caret after a line comment, the toolbar over selected
    text, a double click on tabs (2), whether a file opens in the split that has it, whether an unchanged tab makes room for
    the next file, equal splits, pinned tabs on the left, a larger font and the scratches in the Project view, whether Enter in a tree
    moves the focus to the editor, a project's README on the first start, the numbers of usages,
    results and recent projects, files and places (5), collapsing below a node, icons in the headers of tool windows and dragging by those,
    shortcuts in words on macOS ("Cmd+Shift+A"), menu items on the right button's release (not on Windows), the arrows from a list's end to
    its start, double presses of ⇧ and other modifiers, a [modal](#settings-dialog) Settings dialog, and boxes and colors of code in
    documentation (3).
  - Its search, which starts when the typing stops: by text, by the title of a group and by parts of an id, which then shows below the
    text. What was found is marked (`marked_label.rs`). "Show modified only". The arrow that sets a single setting back.
  - The dialog's search shows what it found on the page.
- **Missing:**
  - Those of Git, and `editor.open.tabs.in.main.window`: files always open in the main window, as Jolt's other windows hold a single tab.
  - Those of what Jolt doesn't have, which it leaves out.
- **Differs:** without names of special characters, NUL, ESC and DEL have no width; IntelliJ shows what the font has for them, a box or
  a gap.
- **Checked** against the reference with only Jolt's settings on its page, in Islands Dark and Light: all, scrolled, changed, modified only,
  five searches and none found: only letter edges differ. The marks on a line copied without selecting it and the size of line numbers in the
  editor, against the reference. Special characters without names and both arrows for tabs: the long one is the same, the short one's
  slanted lines have other edges. The texts of 625 shortcuts in words: the same. Documentation without boxes, without colors and with
  colors in inline code (JSON), over several lines, in links and lists, and the larger font in the Project view: only letter edges differ.
  The parts that equal splits get and the group that is current after one closes, in 28 cases: the same. The split a file opens in,
  the tab that makes room and what Enter on several files opens: the same. The rest by tests and in the app.
- **Not checked:** Linux and Windows.

#### Keymap page

- **Works:**
  - The keymaps the reference build bundles, for the system Jolt runs on: choosing one, its
    description (help icon and the list's tooltips), and duplicating, renaming, restoring and deleting
    the user's own. Changing a bundled keymap makes a copy of it.
  - The action tree with icons, shortcuts, changed actions in blue, inherited shortcuts and their
    links, tooltips and hints for cut-off rows.
  - The filter by text; Find Actions by Shortcut with one or two strokes; both bring back what was
    expanded and selected.
  - Edit Shortcuts by Enter, double click, the button and right click: add a keyboard shortcut,
    remove one or all, reset.
  - Conflicts with macOS's shortcuts: the panel below the tree and its links, the toolbar's button,
    the dialog's list and the question about removing them. Read from macOS's settings, again when
    the window becomes active.
- **Missing:**
  - Conflicts with macOS's shortcuts: the notification when one is pressed, and muting them.
  - Names actions get in code (Add rule), and actions registered in code (Run, ⌃R).
  - Mouse shortcuts, abbreviations and double-press modifiers: not shown, added or searched.
  - The Tool Windows, External Tools, External Build Systems and Debugger Actions groups; macros and
    quick lists are empty.
  - Synonyms in the filter; the description in the status bar.
  - The Get more keymaps link does nothing.
- **Checked:** pixels with the reference, dark: the plain, expanded and filtered tree, the Edit
  Shortcuts popup and menu, the Find Shortcut popup, the tooltip, the keymap row (chosen, naming,
  a name in use, a copy), its list and menus, the conflicts panel (a link hovered), its button on
  and off, the dialog with a conflict and the question; a row that is cut off, selected and with the hint for its rest. Light:
  the filtered tree, the panel.
- **Differs:**
  - IntelliJ's own name is left out of the keymaps' names and descriptions ("IntelliJ IDEA Classic" is
    "Classic", listed by that name).
  - Keymaps are kept in Jolt's options file, not as an XML file each.
  - The panel counts one conflict less: ⌃C is the Terminal plugin's.
- **Not checked:** the popups' and the keymap row's light looks and the
  descriptions' tooltips against the reference; the
  scroll position right after filtering; Linux and Windows.

## Language server client

`jolt-lsp`, ported from `platform/lsp-impl`, and `language_servers.rs` in `jolt-workbench`, which
runs the servers that the plugins name. So far those are rust-analyzer, gopls, ty, Ruff,
TypeScript, clangd, Visual Studio Code's for HTML, CSS and JSON, yaml-language-server, Tombi and bash-language-server.

- **Works:** starting and stopping a server, incremental and full text sync, saves, diagnostics that
  follow edits, requests with cancellation, progress, messages for the user. In the app:
  - A server starts with the first open file it is for, once the project is trusted, and stops with
    the project's window. Excluded and too large files don't count.
  - Its progress shows in the status bar and can be cancelled if the server allows it.
  - A crashed server restarts, up to three times in three minutes.
  - rust-analyzer gets every Cargo workspace in the project, not only the one in its folder.
  - Diagnostics that a server only gives when asked (`textDocument/diagnostic`), beside those it sends: TypeScript, ty and
    Ruff give all of theirs so, rust-analyzer those it finds itself. Jolt asks 250 ms after a change, about the changed file
    first, then the other files that show, then the other tabs (`pulled_diagnostics.rs`, `pulling.rs`).
  - Settings that a server asks for (`workspace/configuration`): those that its plugin has for it. It is also told them once
    it runs, as some servers only listen.
  - A missing server is offered for installation, saying the command that runs; once, if one package has several.
  - A server can ask to show a file, with something selected, or a web page (`window/showDocument`).
  - The status bar's Language Services widget (`language_service_widget.rs`): an icon for each of the
    file's servers with a dot for its state, and a popup that lists all servers with their versions,
    restarts them, stops those of other files, and shows what a crashed one last wrote.
  - Servers hear of files that change on the disk, if they ask to (`workspace/didChangeWatchedFiles`):
    Ruff takes new settings from `ruff.toml` at once.
  - Programs get the login shell's environment, also when Jolt is started from the Dock
    (`jolt-env`).
- **Missing:**
  - Downloading a server: Download opens its page in the browser.
  - Settings for servers, servers of one's own. Without them a server's row in the widget's popup does
    nothing, and has no settings button.
  - The widget's More Languages, which would look for plugins, and the widget in a detached window.
  - A Cargo workspace added while Jolt runs is loaded only after the project is reopened; only the
    first 20 are loaded.
  - A server that was installed outside Jolt is found only after the project is reopened.
  - Git doesn't use the login shell's environment yet.
  - Diagnostics of the whole project (`workspace/diagnostic`) and of files related to the one asked about. So TypeScript's,
    ty's and Ruff's are known only for open files.
  - Capabilities registered later (`client/registerCapability`) other than watched files. Jolt doesn't
    announce them, so servers don't rely on them.
  - Choosing an action in a server's message (`window/showMessageRequest`): answered with none.
  - Sockets instead of standard streams, the server log view.
- **Differs:**
  - Jolt tells the server its process ID, so that a server can exit if Jolt crashes.
  - A crashed server's error output opens as a temporary file, not as one only in memory.
  - After a change Jolt asks about the other open files again, if the server says that they depend on each other. IntelliJ
    asks only about the changed one, so errors that a change causes elsewhere show only once that file is edited.
- **Checked:** clangd 21 (Apple's), on small CMake, C++ and C projects: errors, fixes, completion with includes, parameters,
  documentation, declarations, implementations, callers, subtypes, renaming, reformatting, hints and colors.
  vscode-langservers-extracted 4.10.0, yaml-language-server 2.0.0, Tombi 1.12.4 and bash-language-server 5.8.1, on a file each:
  errors, completion, documentation, reformatting (not shell), renaming a tag, going to a CSS variable and a shell function, the
  schema's lens; the offer, with a stand-in for npm. TypeScript 7.1.2, on a small project: errors, also those that a change causes in another open file, fixes, completion
  with imports, parameters, documentation, declarations (also into libraries), implementations, usages, callers, renaming
  across files, organizing imports, reformatting, hints, lenses, colors and the offer to install it. gopls 0.25.0, and ty 1.5.0 with Ruff 0.17.8, on small projects: errors, fixes, completion with imports, parameters, documentation,
  usages, symbols, colors, renaming and reformatting. rust-analyzer 1.100.1, on a small project and on Jolt itself
  (`cargo test -p jolt-lsp --test rust_analyzer -- --ignored`). In the app: starting, edits, undo,
  saves, a crash, quitting, an untrusted project, a failed installation.
- **Not checked:** JSX elements in depth, projects with references or several `tsconfig.json`; ShellCheck and shfmt; `window/showDocument` with a file; the widget against the reference, which has no
  servers; running on Windows and Linux; other servers.

## Git (`plugins/git4idea`)

Apache 2.0.

| Feature | What it is | Status |
|---|---|---|
| [Commit](#commit) | Commit tool window, with or without the staging area | Partial |
| [Log](#log) | Git log with graph and commit details | Partial |
| [Branches](#branches) | Branches popup and branch actions | Partial |
| [Push, pull and update](#push-pull-and-update) | Syncing with remotes | Partial |
| [Merge and rebase](#merge-and-rebase) | Merge and rebase dialogs and processes | Partial |
| [Stash](#stash) | Stashing and unstashing changes | Partial |
| Reset, tags and remotes | Other Git operations | Ported (deleting and pushing tags: see Branches) |
| [Cherry-pick](#cherry-pick) | Applying commits from another branch | Partial |
| [New, moved and deleted files](#new-moved-and-deleted-files) | Telling git of them, with or without a question | Partial |
| [Git settings](#git-settings) | The Git settings page | Partial |

#### Commit

- **Works:**
  - Commit (also ⌘⏎ and ⌃⏎ anywhere in the window), Commit and Push, Stage, Unstage, Rollback, Show Diff, Jump to Source.
  - Commit is the blue button while the focus is in the window, and the message has a focus ring. After a click on it the changes have the
    focus.
  - What a commit lacks (files, a message, conflicts to resolve) shows in red over the buttons until it changes.
  - Open files are saved first. Git runs in the background with the buttons disabled; a balloon says what was committed, or
    shows git's or a hook's error, after which the message and the chosen files are still there.
  - Amend puts the last commit's message in the field, selected, and unticking it brings back the one written before. Amending
    without files changes only the message.
  - Commit All in the staging area with nothing staged: all changes of files under version control. "Commit All when Nothing Is
    Staged" in the gear's menu turns that off.
  - Show on Double-Click, in the menus of the Commit and the Git window: a double click or Enter on a changed file shows its
    comparison or opens the file. Files without a comparison open in any case. Enter leaves the focus in the tree when it opens a
    file, but not in the staging area.
  - Configure Local Changes: with or without the staging area.
  - A commit hides the Commit window while it floats, unless "Close Tool Window After Committing" in its menu is off.
  - Renamed files (the old name goes too) and finishing a merge, which takes all that is staged.
  - Only some changes or lines of a file, as chosen in its [comparison](#diff). The tree then shows a third state in the
    file's box and "3 of 11 changes" beside its name. What was left out stays unticked after the commit. The commit keeps the file's
    encoding and line separators, also from the gutter's popup.
  - Names with characters that are patterns to git, as `[id].tsx`: only that file is staged, committed or rolled back. Names with a
    backslash on macOS and Linux.
  - A new file where a moved or removed one was isn't committed with that one unless it is ticked, too.
  - Some of the files while a cherry-pick is in conflict, which `git commit` with paths refuses.
  - More files than fit in one command on Windows.
  - The line under the toolbar while the tree is scrolled, also in the log and the Problems window.
  - Message history (the clock, or ⌃M in the window): the last 25 messages of commits, amended ones and stashes. Moving
    through the list shows each in the field, typing searches the whole messages, Escape brings back what was there.
  - The message stays after a commit and when the project is opened again. The message that git prepares for a merge or a squash,
    and the text of `commit.template`, come into the field; a template's comment lines are left out of the commit.
  - Long lines wrap in the field, which scrolls with a bar of its own.
  - The message is checked for a blank line after the subject and for too long lines, as the settings say: underlines, the
    error under the mouse, a bulb, and ⌥⏎ with what adds the line, wraps one line or reformats the whole message (⌥⌘L). F2 goes
    to the next problem.
  - The margin line, and wrapping while typing (with one caret).
  - Settings | Version Control | Commit: the three checks with their severity and lengths, the margin, wrapping while typing,
    clearing the initial message. Enabling and severities also by keys and in the table's popup.
  - The Rollback dialog opens with everything unfolded, or down to the chosen files. A double click or Enter shows the diff; "Delete
    local copies" is remembered.
  - Renamed and moved files say where they were, also in the staging area, the log and Push.
  - One changes tree for the Commit window, the staging area, Rollback, the log's changes and Push: several rows selected, Space
    ticks them, Copy takes their texts, ⌘D and Enter show the diff of all of them, the crosshair finds the open file.
  - The staging area's rows have their Stage or Unstage button under the mouse and on the selected row, with its tooltip.
  - The trees' context menus by IntelliJ's rules. Delete rolls back a change or deletes an unversioned file, after asking.
  - Add to .gitignore (the ones above the file, or a new one after a question), .git/info/exclude and Remove from Repository.
  - The trees' View Options: Group By Directory and Module (⌃M), and Ignored Files. Kept per project,
    with what is open and selected after a refresh as IntelliJ keeps it.
  - More than 1,000 unversioned or ignored files show as a count with a "browse" link to a dialog with all of them: Add to VCS,
    Delete, the ignore actions, Group By; Enter and a double click open the files.
- **Checked:**
  - Commit's and the staging area's trees in light: hovered, one and several rows chosen, folded, the button hovered and pressed,
    its tooltip; their menus entry by entry for changed, added, renamed, unversioned and mixed files. The Rollback and Push
    trees and the log's changes against the build before they shared a tree.
  - View Options in light: the popups with every row hovered and ticked; the Commit and Rollback trees and the dialog through each
    grouping with and without a selection; ignored files and folders; the "browse" row; the dialog's toolbar, folding and menus.
    The same for the staging area's tree and the Push dialog's.
    In Jolt only: what the dialog's actions do, and the shortcuts in the message.
  - The question about a new .gitignore. In Jolt only: what the ignore actions and Remove from Repository write.
  - The settings page in light: at rest, with each check chosen, off, with another severity and with unsaved changes; its
    keys and Reset. The message's underlines, popup and list; 24 wrapped texts, and ones wrapped while typing.
  - The Rollback dialog in light: nothing, all and one file chosen, the box ticked and disabled, both scroll bars.
  - The message, its border, the buttons and the red text against IntelliJ with the focus in the message, the tree and an editor
    (light). The amended message's selection by eye.
  - The history's list with eight messages, its place, hovered rows and what the field shows meanwhile; cancelling; wrapped and
    many lines with the scroll bar at both ends (light). Dark by eye, and by use only: searching, choosing by key and mouse,
    undo, copying, and merge, squash and template texts with and without the staging area.
  - Real commits: a failing hook, an unsaved file, amending, a rename, a merge, staged files only, push after the commit, from the
    floating window with and without hiding it.
  - The menus of the gear, the header and the tabs, by their entries, and the submenus "Show on Double-Click" and "Configure Local
    Changes" pixel by pixel and by their places (light). What a double click and Enter do in both trees, in Jolt; Enter in the
    staging area and the Commit button's text against IntelliJ.
  - Commits of parts, whose results are the same in both: single lines with a whole file, three of four changes, a renamed file,
    amending with unsaved text. In Jolt only: a file in Latin-1 with Windows line separators, byte by byte, also from the
    gutter's popup; the same with a renamed file.
  - 2,000 random commits and rollbacks (`random_changes` in `jolt-git`): what was ticked is taken, whole or in part, and the other
    files, the disk and what else is staged stay as they were.
  - Clicks on partly ticked files and folders. The line under the toolbars, but for the Problems window's.
  - The changes tree in dark with ticked, selected, focused and hovered rows: the same but for the edges of letters.
- **Differs:** an `.iml` file has the icon of XML files. IntelliJ's own is the shape of its logo.
- **Not checked:** the staging area's operation texts and balloons against IntelliJ; a red text that is taller than one line; the
  history's list while searching against IntelliJ, and its edges on screen; the ignore actions from the
  Project view, tabs and the main menu; Remove from Repository's error.
- **Missing:**
  - ⌥⇧⏎, which lists the other ways to commit.
  - Shelve in the Changes toolbar does nothing.
  - The commit options gear and the amend link.
  - Spell checking in the message.
  - On the settings page: Edit Severities…, and the severities Grammar Error, Typo and Style Suggestion; ⌘C for a row's text. The
    checks before a commit show but do nothing (Reformat code, Optimize imports, Cleanup, Analyze code, Check TODO, running
    them after the commit); Rearrange code, Update copyright and Run Configuration aren't there.
  - A changed template file is only noticed when the window refreshes.
  - Stash tab, partial staging, before-commit checks.
  - A double click on a file with conflicts opens it; IntelliJ opens its merge window.
  - Leaving out parts of a file while the staging area is off can't be switched off (the Changelists page).
  - Changelists (also the dialog's Move to Another Changelist), the Merge Conflicts node, and grouping by repository.
  - In the trees' menus: shelving, stashing files, comparing with a revision or branch, Local History.
  - Errors of rolling back don't have IntelliJ's tab in the Messages tool window.
- **Differs:** after a fix in the message IntelliJ leaves the bulb there, though nothing is left to do. Rollback's tree opens up to
  17 points further down when the chosen file is far down in it.
- **To look into:**
  - At 1280×1000 in the default layout, the Commit tool window sits 5 px higher than the
    reference's.
  - Once, after a refresh added unversioned files, the changes tree scrolled by 6 px.

#### Log

**Tabs**

- **Works** (`log_tabs.rs`, `log_requests.rs`):
  - The plus button and "Open New Git Log Tab" in Find Action open another tab of the log. It takes the filters of the tab in front, and
    then has filters, graph options, a selection and a comparison of its own.
  - Further tabs close by their cross, a middle click or their menu, which also pins them; Alt with a click closes the others.
  - They come back with the project, each with its filters. Of those without filters only one does.
  - The arrow beside the plus: Show History for the editor's file, and the log's settings.
  - "View in new tab" for a commit that the filters hide, and "Show divergence in Git log" in the Push dialog.
  - An annotation's commit is shown in a tab that has it, the one in front first.
  - A tab behind takes in new commits when it comes to the front.
  - The commits' table gets the focus with the Git window or a tab.
  - Speed Search in the menu of the Git, Commit and Changes windows searches the changed files, in that of the Hierarchy and
    Repositories windows their trees, and in a file's history the commits.
  - "Update Info", a tab behind the others with the commits that an update, a pull, a merge or a push brought, named by the time. The
    ones after it share the tab, whose arrow lists them. They have no branches, and don't come back after a restart.
  - Logs, updates and histories can each share one tab with an arrow that lists them ("Merge Tabs to 'Log' Group" in the tab's menu), or
    have a tab each ("Split 'Log' Group"). Updates and histories share one at first, which is kept; logs have one each after a restart.
  - Tabs that don't fit scroll, and an arrow lists those out of view.
  - The log in an editor tab (`editor_area/logs.rs`), from the arrow's popup, or with the log's filters from its toolbar and Find Action.
    - Its tab has the name of its filters, and splits, pins, sorts and moves like the others, also into a window of its own. Its
      menus open there; comparisons and the Changes window open in the frame.
    - A comparison opened from it closes with it, and Escape goes back to the log.
    - These logs come back with the project too, one of those without filters. The navigation bar, Recent Files and the Switcher have them.
- **Checked** against the reference: one to three tabs, opened, closed, pinned and stepped through; the tab's menu, the list of tabs and
  the arrow's popup with their places; the balloon with its links; light. In Jolt only: a restart, "View in new tab", a comparison
  opened from one tab and closed from another.
  - Update Info: one and two updates, their list, the tab pinned, dark; one filtered by paths, light. In Jolt only: closing it, a real
    update and a real pull, light.
  - In an editor tab, light and dark: without filters, with a branch and a path, a commit selected, the branches open; the new button's
    and the tab's tooltip, the tab's menu, Recent Files. In Jolt only: a restart, a window of its own, a split, comparisons.
  - Merging and splitting, dark: two logs, two and three histories, three updates; the tab, its list and menu; which tab is in front
    after, and where a further history opens; more tabs than there is room for, and the arrow's list of them.
- **Not checked:** a fetch while the log is in an editor tab.
- **Differs:**
  - A new editor tab has its name at once. IntelliJ's shows an internal number until its filters change.
  - Merging logs when some already share a tab keeps them all. IntelliJ loses those that were in it.
- **Missing:**
  - Worktrees and Open External Git Repository Log (marked in the arrow's popup).

**Table and selection**

- **Works:**
  - Selection as IntelliJ's: Cmd/Ctrl click toggles, Shift click and drag extend from the anchor, a
    right press selects its row unless several are selected, Ctrl click on macOS shows the menu.
  - Keys: Up, Down, Page Up/Down, Home, End and the keymap's caret moves move the selection and
    scroll as `ScrollingUtil` and `JBViewport` do; Left/Right go to the child/parent commit;
    Shift extends; Cmd+A selects all; Cmd+C copies the rows.
  - Selected runs round only their outer corners; each subject starts after its own row's graph.
  - Columns move and resize by dragging over the rows (`InvisibleResizableHeader`); a double click
    on an edge measures the column again. Order and widths are kept: the order for all projects, widths for each.
  - In a narrow table the columns share the room, and a commit's labels go next to its graph.
  - The current branch's commits have a background, unless the log is filtered to that branch. One's own commits are bold: the
    author, or all columns while the Author column is hidden.
  - Cmd+D and a double click compare the selected commit. The navigation bar shows what is selected.
  - Cut-off cells show a hint (see Expanded item hints).
  - All commits. The last 1000 show at once, the others as soon as they are read; the messages of older ones come once their rows
    are in view, until then the row says "Loading…". A refresh reads what is new.
  - A blue strip moves along the top while the log is read or filtered for longer than 300 ms, and then fades out. Three dots move
    under the last row while more matches of a filter are looked for. It has its first ones soon, and looks further once the last
    row is in view.
  - View Options (the eye): Compact References View, Tag Names, Long Edges, Commit Timestamp, References on the Left, Columns; My
    Commits, Merge Commits, Current Branch. The popup stays open for them. Long Edges and the highlighting are kept per project, the
    rest for all, with the file histories.
  - Not Cherry-Picked Commits: grays the commits of a branch that the current one has too, itself or as a pick (the same author, time
    and message, or named by "cherry picked from commit"). It takes the branch that the log is filtered to, or asks for one; a
    refresh compares again, another filter ends it, which a balloon tells.
  - The GPG Signature column (View Options | Columns, off at first), also in a file's history: whether git finds a commit's signature
    good, for GPG and SSH keys. It loads what is in view. The column has a fixed width.
  - Links in subjects (see Links in commit messages below).
- **Checked:** selection, anchor, lead and scroll after each click and key; selection runs; column
  resize, move and mid-drag, pixel for pixel. View Options: the popup and its submenus, each option on and off, the branches to
  compare with and where that popup opens by click and by key, grayed commits, a selected one, the balloon. The signature column
  with good, unknown, expired, revoked, uncheckable, bad and no signatures, moved to each place, dark. Subjects with tabs, of
  two lines, and too long.
- **Checked,** all commits: a log of 1,300 at its top, further down and at its end; where the list goes when a filter is set,
  narrowed and cleared while it is scrolled down; the strip and the dots, light and dark. In Jolt only, 200,000 commits and 646 branches
  and tags: read in 3 seconds behind the first ones by an unoptimised build; all selected; an old commit by its hash; a rare text; an old
  file's history; a collapsed line.
- **Not checked:** a long submenu moved to stay on the screen, which was asleep.
- **Differs:** Git > Selected Directory offers .git/info/exclude while the log's table has the focus. IntelliJ takes the selected
  commit's changes for the files then: it hides that entry, and enables Add, which would add the files of those names on the disk.
- **Missing:**
  - Dragging past the table's ends doesn't scroll it.
  - "Comparing Branches…" can't be canceled.
  - The moving strip over the branches tree and the staging area's tree.
  - Rows beyond about 640,000 are drawn a little off, as gpui counts in 32-bit numbers.
- **None, as in IntelliJ:** typing over the table (speed search waits for `vcs.log.speedsearch`). A file's history has it.

**Context menu and toolbar**

- **Works** (`commit_actions.rs`):
  - Refresh, Cherry-pick, Copy Revision Number, Revert Commit. With several commits, Copy Revision Number copies their hashes,
    Cherry-Pick and Revert apply them one by one, and the menu hides and disables what IntelliJ's does.
  - Checkout: the commit's branches, and the commit itself. What stands in its way: see [Branches](#branches).
  - Reset Current Branch to Here, soft, mixed, hard or keeping changes; the last kind is remembered.
  - Undo Commit: a soft reset for the newest commit, whose message comes back to the Commit window. Not for one that a
    protected remote branch has.
  - Push All up to Here opens the Push dialog for the commits up to that one.
  - Rebase the current branch onto the commit. A submenu for each branch and tag on it, with the entries of the Branches popup, all of
    them under "Branches" or "Tags" when there are many.
  - New Branch, with a name suggested from a remote branch there; New Tag, signed where the settings of Git say so.
  - Go to Parent or Child Commit. With several a numbered popup asks which one.
  - Compare Versions of two commits, and Compare with Local: see [Comparing commits](#comparing-commits).
  - Edit Commit Message, Fixup, Squash Into, Drop and Squash Commits: see [Editing commits](#editing-commits).
- **Checked** against the reference: the entries for plain commits, the newest, ones with a long, a local, a remote and seven
  branches and with tags; the dialogs of Reset, New Branch, New Tag and Push, light and dark; the parents' popup; the question about
  local changes, also narrow. In Jolt only, in a repository made for it: each action, each kind of reset with changes in the way,
  deleting a tag here and on the remote, and bringing it back.
- **Differs:**
  - Undo Commit is disabled for a branch's first commit, where IntelliJ fails, and brings the message back only when it worked.
- **Missing:**
  - Undo Commit doesn't ask for a changelist, as there are none.
  - Find Action doesn't have the options of the log and the file histories.

**Details and changes**

- **Works:**
  - Several commits show a details panel each, up to 50 and the overflow label, and their changes
    merged.
  - Reselecting shows loaded details and changes at once; the details keep their scroll position.
  - "Commit details" until a selection change leaves nothing selected, then "No commits selected".
  - The first 100 branches and the first 100 tags on a commit, then how many more there are.
  - Show all and Hide after the branches that contain a commit; links in the message, and e-mail addresses.
  - The commit's signature with its icon, whose tooltip tells the key and who signed, or why it can't be verified.
  - A subject much longer than its limit goes on below (where the commit message inspection for it is on), messages over 3000 lines or
    50,000 characters are cut, and long words break.
  - Changes: multiple selection; Diff shows the selected ones; a double click, Enter or Diff opens
    the diff preview (see Diff).
  - Open Repository Version opens the selected files as the commit left them ([Files at a revision](#files-at-a-revision)).
  - Compare with Local and Compare Before with Local compare the files after or before the commit with those on the disk, a renamed one
    with its new name; Edit Source (Cmd+Down) opens those that are there.
  - Revert Selected Changes, Cherry-Pick Selected Changes and Get from Revision
    ([Changes of single files](#changes-of-single-files)).
  - A merge shows the files that differ from all of its parents, or "No merged conflicts." and a link. With Show Changes to Parents
    (menu, or that link) a closed group follows for each parent, with its files and their count. The comparison goes through all of them.
  - Show Only Affected Changes, a folder button in the toolbar while the log is filtered by paths. Kept per project.
  - Commits with more than 50,000 changes ask first.
  - Create Patch… with nothing selected takes all files.
  - Presentation settings (the eye): Group By Directory and Module (Ctrl+P, Ctrl+M) keeping the
    selection, and Show Details. Both kept per project.
  - Show Diff Preview (the eye): the comparison of the selected file, or of the first of several, below the log or at its right (Diff
    Preview Location). Previous and next file go through the commit's files and select them in the tree. For all projects.
  - The dividers stop where IntelliJ's do (`log_layout.rs`), in a file's history too.
  - Another commit's files come up with nothing selected.
  - Settings | Version Control | Log: the options of the log and of the file histories with their columns. The open ones follow.
- **Differs:**
  - A merge's file is compared in two columns, the first parent and the merge; IntelliJ shows both parents beside it (three columns).
  - Revert, Cherry-Pick and Create Patch… take a merge's file as against its first parent. A patch has each file once, where IntelliJ
    repeats those in the parents' groups.
  - Among several commits, a file that a merge renamed counts as renamed. IntelliJ lists its old name as well.
  - "Show anyway" for very many changes shows them; IntelliJ's link leads back to the question.
  - The signature's tooltip shows the signer's address in angle brackets, which IntelliJ loses as an HTML tag. While another commit's
    signature loads there is none; IntelliJ still shows the one before.
- **Checked:** merges of two and three parents with and without files of their own, with and without the groups, open and closed, dark; the
  link; the folder button off, on and hovered, its tooltip; the menu for a file, a parent's file, a group, nothing selected, two
  commits and none; a merge in the Push dialog.
  - Also: stacked details, overflow label, copied text, each grouping and hidden details; the menu's entries with one and with
    several commits; comparisons with the local files of a changed, a renamed and a missing file, and among two.
- **Checked:** the preview at both places with one file, several and none, light and dark, in windows 620 and 1200 wide; going to the
  next file; the popup as it opens and after each choice in it; each divider dragged to both ends. The settings page: scrolled, with
  options off, a number out of range, the arrow keys, Revert changes, Apply with the log behind it, dark.
- **Not checked:** the question for very many changes, and the text when no change affects the paths, on screen.
- **Missing:**
  - The menu's Extract and Drop Selected Changes are marked. On the settings page the issue preview and the index are, as Jolt has
    neither.
  - The three-sided comparison of a merge's file.

**Links in commit messages**

- **Works,** in the log, its details and a file's history (`commit_links.rs`; `hashes.rs` in `jolt-git`):
  - Web addresses.
  - `fixup!`, `squash!` and `amend!`, each to the commit it names: the nearest one below with that subject, up to a merge.
  - In the details also hashes of commits, whole or shortened to 7 digits and more.
  - Going to a commit takes the focus along. A balloon tells when the filters hide it, and offers to reset them; in a file's history,
    when it isn't there, with links to all branches and to the log.
  - The Push dialog's commits and details have addresses only.
- **Checked** against the reference: rows and details of 20 commits, selected ones, matches of the text filter across links, a hint of a
  cut-off subject, labels on the left, where the hand cursor starts and ends, the links' line while hovered, clicks on each kind of
  them, the balloons, 23 branches shown and hidden; dark.
- **Differs:**
  - An address in `<…>` or quotes ends before them. IntelliJ takes the bracket or quote along, as a piece of its HTML code.
  - With the text filter's matches marked, links behind a match work, and other text there isn't clickable. IntelliJ mixes these up
    (`SimpleColoredComponent.ColoredIteratorImpl.split` hands on the wrong tag).
  - Hashes that several commits share, or of commits that no branch or tag leads to, aren't links.
- **Missing:** links to issues, with their preview (the Issue Navigation page).

**Graph**

- **Works:**
  - A filtered graph keeps the whole graph's layout and colors and joins shown commits through
    hidden ones with dotted edges (`FilteredController`).
  - Edges stroked as Java2D strokes them (pixel centers, round caps).
  - Edges of 30 rows and more show only at their ends, with arrows; one to a commit that isn't among those read has an arrow, too.
  - An arrow under the mouse is highlighted alone and has a tooltip that says where it leads; a click selects that commit in the
    middle of the list.
  - While only branches filter the log: hovering a node or edge highlights the linear stretch a
    click would collapse, with the hand cursor; a click collapses or expands it, keeping
    selection and scroll; collapses last until the log reloads.
  - The Graph Options button: commits sorted by date or topologically (a branch's commits together), First Parent, which follows only
    the first parent of each merge, and No Merges. They are kept with the project. The button has a dot while they differ from the
    usual, and the tab's name says "--first-parent" and "--no-merges".
  - Collapse and Expand Linear Branches there, with a progress window if it takes long.
- **Checked:** filtered and unfiltered edges, hovered nodes and edges, a branch head, a fork, a
  collapse and its expansion, arrows, one of them hovered, its tooltip and its click, pixel for pixel. Each graph option alone and
  with others, with a text filter, over an empty log, collapsed and expanded, over all 180 commits, with the place in the list and the
  selection afterwards; the button, its popup and the progress window, light and dark. In Jolt only, on 200,000 commits: an option
  answers in half a second, collapsing all branches in one.
- **Differs:**
  - Opening a toolbar's popup doesn't scroll the list to its selected row (in IntelliJ a side effect of
    `Utils.expandActionGroup`, which looks for a place to show that it is loading).
  - Collapse and Expand turn gray in the open popup as soon as the graph can't be collapsed any more, in IntelliJ not right away.
- **Missing:** Linear Bek merge collapsing, which IntelliJ has switched off; Collapse and Expand Linear Branches in Find Action.

**Labels**

- **Works:**
  - A tooltip listing the references (`TooltipReferencesPanel` in an `IdeTooltip`), up to 10 then
    "... N more in details pane", over the labels (from 8 px before them).
  - While the pointer is on a cut-off cell's labels, the cell doesn't expand, so their tooltip
    shows.
  - One label for all, or one for each branch and one for the tags; a branch and the one it tracks share one ("origin & main"). Long
    names are shortened, and what has no room becomes icons. On the right, or on the left before the subject.
  - "Detached HEAD" with a warning and its tooltip while no branch is checked out.
- **Checked:** HEAD with a branch, two branches of one type, a tag at the bottom (balloon above),
  delays, a move, a click, leaving the table, a cut-off subject's labels. In wide and narrow columns, on both sides, compact and not,
  with and without tag names: tags alone, two tracked branches on one commit, seven branches, long names, a detached HEAD; in dark.
- **Not checked:** the label of a branch being rebased, on screen.
- **Missing:** bookmarks.

**Go to Hash/Branch/Tag**

- **Works** (`go_to_ref.rs`): Cmd+F in the log or in a file's history, or the magnifier in the toolbar, asks for a hash, branch or tag.
  - Typing lists the branches and tags as completion finds names in code: "fsr" finds "feature/some-really-…". Choosing one goes there.
  - Enter takes the first branch or tag that starts as the text, or else a commit by 4 or more digits of its hash. Quotes and
    parentheses around it don't matter.
  - While the log is still being read an icon turns until the commit is there. Escape cancels.
  - A balloon tells what isn't a hash, what isn't found, and what the filters hide, with a link to clear them.
- **Checked** against the reference, light and dark: the popup empty, with a text and while it waits, the lists for ten texts, the button
  and its tooltip, the focus in each part of the log, the rows reached and how the list scrolls to them, Escape, a click outside,
  Enter with modifiers, each message, a file's history. In Jolt only: 200,000 commits, while they are read.
- **Differs:** IntelliJ takes the text in "… does not look like a commit hash" as HTML, so that `<b>` in it makes the rest bold.

**Text filter**

- **Works:**
  - Applies on Enter, on leaving the field or by its clear icon (not while typing).
  - Whole messages, case ignored unless matched, regular expressions when on. What isn't in memory git searches (`filterer.rs` in `jolt-vcs-log`).
  - Hashes (7 to 64 hex digits) show the commits they start and those mentioning them.
  - Matches highlighted in subjects.
  - Changed filters re-measure the Author and Date columns and keep the first selected or top commit
    in place.
  - Focus ring, hovered selected option, the help tooltip.
  - Search history (see Text fields); Enter remembers a message, leaving the field doesn't.
- **Checked:** plain text, other case, leading spaces, short and full hashes, regex characters
  with the option off and on, match case, a common letter, a selected commit kept and filtered
  out, no match; rows, highlights, graph, columns, scroll, details and tab name.
- **Checked** against the reference: the toolbar 626, 577, 528 and 479 wide, where the field and the filters give up the same room, and
  where the filters' popups open, light and dark.

**Branch, User, Date and Paths filters**

- **Works:**
  - Each shows its name, then its value and a cross once set; clears from the cross, a middle click
    or Delete in its popup; brightens on hover; the popup opens under it lined up with its text.
  - Branch: Recent, Favorites, the favorite branches with stars (toggle without closing), Local and
    each remote; values can be names, regular expressions, exclusions, hashes or ranges.
  - User: me and recent values; the current user isn't bold while filtered by me alone.
  - Date: Select…, Last 24 hours, Last 7 days.
  - Paths: Select… (a path a line), Select in Tree…, recent paths; "src/ + 1"; commits from
    `git log --full-history --simplify-merges -- paths`.
  - The popups are the same for the log and a file's history (`filter_popups.rs`).
  - Typing in the Branch and User popups filters them (`FlatSpeedSearchPopup`).
  - Select… in Branch and User opens the text popup (`MultilinePopupBuilder`); Cmd+Enter applies. It is as large as its text.
  - Typing there lists the branches, or the users and "me", as completion finds names in code, for a branch also after `..` or a
    minus.
    Enter puts one in with a line break, Tab without one; ⌃Space lists all, Escape closes only the list.
  - The tab is named after the filters; Reset Filters clears them; a wider filter row moves filters
    behind the expand icon, the text field shrinking to 150.
  - Empty states: "No commits matching filters" with Reset Filters.
  - The filters, the text's too, and the recent values are kept with the project.
- **Checked:** each popup and step, positions, a star toggled, filtered tables, the filter row with
  values and hovered, the cross's tooltip, clearing, tab names, popup typing. The text popup with one, four and a long
  value, and its lists key by key, dark; one list, light.
- **Not checked:** a press outside the text popup while its list shows, with a real mouse; more values than the screen has room for.
- **Missing:**
  - Tabbing to a filter: Tab doesn't move the focus in tool windows. The filter has its keys and rings, as on the Git settings page.
  - Reset Filters' link is checked against the code only.

**Select Period dialog (Date > Select…)**

- **Works:**
  - After and Before check boxes, each enabling its date picker (microba's `DatePicker`): the field
    commits on Enter or leaving it; the button (or Alt+C) shows the calendar.
  - The calendar (`jolt_ui::calendar_pane`): year and month buttons, weekdays from Monday, the
    month's days, the keyboard's day framed while focused, today and none; clicks, Enter, Space,
    arrows, Page Up/Down, Escape. Tab goes round the days, today, none and the four arrows, each
    pressed by Space; Enter outside the days takes the keyboard's day.
  - OK sets "Since", "Until" or both.
- **Checked:** the dialog unchecked and checked, the calendar's size, place and contents; its
  focused looks in both Islands themes, the order of Tab and each part's keys.
- **Not checked:** the days' focus frame while macOS has its light appearance, and on Windows and Linux.
- **Missing:** weekday and month names follow Jolt's locale (English, Monday first), not the
  system's.

**Select Paths to Filter by dialog (Paths > Select in Tree…)**

- **Works:**
  - Folders and tracked files, ignored and untracked left out, folders first.
  - Check boxes as `SelectionManager` says (paths under a checked folder checked and disabled).
  - Click toggles (a double click toggles once), Space toggles the selection, Enter opens folders,
    Cmd+A selects all; the 100-path limit with its red label.
  - OK sets the filter and remembers it.
  - Long names scroll sideways.
- **Checked at 2x:** unchecked, checked and expanded, disabled files, unfocused selection, reopened, a long name,
  Space over 13 rows, all 105 rows to the limit, a double click, resized to 600×500.
- **Missing:** module names and icons (no modules).

**Branches panel**

- **Works:**
  - The search field filters the tree (`BranchesFilteringSpeedSearch`): matches highlighted, best
    one selected, red when nothing matches.
  - Cmd+F goes from the tree to the search field and back.
  - Toolbar: New Branch, Delete, Toggle Favorite, Navigate Log to Branch, Expand and Collapse All.
  - Its right-click menu runs the branches popup's actions.
  - Hide Branches folds it to a stripe with a "Branches" button, which is kept for the project.
  - The open folders and the selection are kept for the project.
  - Order: current branch, favorites, folders with favorites, other folders, other refs.
  - An empty repository's current branch shows before its first commit.
- **Checked:** a branch selected, a favorite toggled, navigating, folded, the stripe hovered and clicked.
- **Not checked** against the reference: Cmd+F, which needs the real focus there.
- **Differs:**
  - The branch node icon's line sits half a pixel higher (IntelliJ recolors the light
    artwork; the rule is still to be found).
  - Another log opens with the folders and selection as they were left last; IntelliJ's with those from when the project opened.
- **Missing:** Compare with Current (enabled, not ported); Show My Branches and settings are
  marked; Hide Branches isn't in Find Action; selecting a branch does nothing (as IntelliJ by default).

**Empty repository**

- **Works:** "No changes committed." with Commit Local Changes and its shortcut, "Loading commits…"
  while loading.
- **Checked:** pixel for pixel.

#### Comparing commits

- **Works** (`compared_changes.rs`): the files that differ between two commits, or between a commit, a branch or a tag and those on
  the disk, in the Changes tool window at the left.
  - One comparison at a time. Another one takes its place, and the tab of its files' comparison closes. Closing the tab takes the
    window away.
  - While the log is filtered by paths only files below them are compared, and the title tells the paths.
  - Show Diff (⌘D, F7, Enter, a double click) in a tab that follows the selection, Show Diff in a New Tab, Create Patch….
  - With the files on the disk also Get, which brings files back as the commit has them, a renamed one under its old name, and Refresh
    (⌘R). Unsaved files are saved first.
  - Show Diff with Working Tree of a branch or tag: a line tells what is compared, with a link that swaps the sides. That is kept per
    project. Get from Branch; no Refresh and no Create Patch….
  - Edit Source (⌘↓, F4) opens the files that are on the disk.
  - Grouping (the eye), Expand All, Collapse All, speed search. Refreshing, also after Get, keeps the selection and what is open.
- **Checked** against the reference, light and dark: one and two commits, without differences, a row selected and hovered, the tab
  hovered, tooltips, the eye's popup, the files' menu, the comparison's tab. A branch: both sides first, the link hovered and
  clicked, also with a file selected, a narrow window, loading. In Jolt only: Get of a changed, an added, a deleted and a renamed
  file, canceled and confirmed; Refresh; Create Patch…; hiding the window and closing its tab; editing the local side at the left; a
  branch that is gone.
- **Differs:**
  - Get never writes over another file that is where the renamed one was. Get from Branch can be undone, and leaves changed
    files unstaged, where IntelliJ has git check them out.
  - The line about a branch always shows. IntelliJ's has no height while git works, and never when git answers at once.
- **Not checked:** the error's text on screen, paths in the title on screen; Edit Source in the reference.

#### All files of a commit

- **Works** (`affected_files.rs`, `changes_window.rs`): Show All Affected Files in a file's history lists all files of the commit in the
  Changes tool window, over the commit's details. It takes the place of a comparison there, and the other way round.
  - The file whose history it is comes up selected.
  - Toolbar and menu do what the log's do for a commit's files: Show Diff in a tab that follows the selection, Edit Source, Revert and
    Cherry-Pick Selected Changes, Create Patch…, Get from Revision, History Up to Here, Copy Revision Number (⌥⇧⌘C).
  - The details with their links, Show all, and a divider that stops where IntelliJ's does.
- **Checked** against the reference, light and dark: ten files flat and by folders, open and closed, with nothing selected, a file and a
  folder selected; the menu and the eye's popup; the tab with more and less room; the divider at both ends; all branches listed; the
  details scrolled; Show Diff and another file selected after it.
- **Checked** in Jolt only: Copy Revision Number, Edit Source.
- **Not checked:** a merge's files on screen, tooltips, a very low window.
- **Missing:** dragging files out of the list; Extract Selected Changes to Separate Commit… and Drop Selected Changes.

#### Repository at a revision

- **Works** (`repository_browser.rs`): Show Repository at Revision in the log lists a commit's folders and files in the Repositories tool
  window, with a tab for each commit. A folder is read when it is opened, and one that is alone in its folder opens as well.
  - Enter, a double click or Jump to Source opens the selected files as the commit has them ([Files at a revision](#files-at-a-revision)),
    in one tab each while the commit's tab is there. Compare with Local compares them with the files on the disk.
  - The navigation bar shows the selected file or folder, and lists the commit's files; choosing one there opens it.
- **Checked** against the reference, light: folders open and closed, one and two tabs, several files selected in different orders,
  the menus of a file and a folder, the comparison, an opened file, the bar's lists, speed search, a narrow window, closing the tabs.
  The window in dark too.
- **Differs:** a file that is gone from the disk is compared with nothing. IntelliJ says "Cannot get content from this revision".
- **Not checked:** submodules on screen, names too long for the window, a folder that git can't read.

#### Branches

- **Works:**
  - Checkout, New Branch, Merge, Rebase, Rename, Delete and Push.
  - Local changes in the way of a checkout, a merge or a reset: a dialog with those files offers to stash them and bring them back
    after it, to overwrite them where that can be done, or to stop (`smart_operation.rs`). It rolls files back and compares them.
  - Untracked files in the way: a notification with their list.
  - Tags: Checkout, Merge and Delete. The notification brings a deleted tag back, or deletes it on the remotes too.
  - The popup's keys: the shortcuts of the actions at its top, also while the filter hides them; Cut, Paste, Undo and Redo for the
    filter while the tree has the focus; while it is filtered, Up, Down, Home and End go from branch to branch and open what one is in.
  - The popup remembers for each project which groups were open, and the folders right in them.
  - A repository with worktrees has a group for them in the popup, before the branches: its own folder, then the open ones and those used
    last, five, and Show All N, which opens the [page with all of them](#all-worktrees-of-a-project). A click goes there, and so does Enter after typing a part of the name. Jolt's own;
    the names are those of the [list of projects](#the-list-of-projects).
  - A branch that another worktree has: Open Worktree…, a question at its checkout (Checkout Anyway, Open Existing Worktree), and
    Update fast-forwards it there.
- **Checked** against the reference: the question about local changes, light and dark, at its first size, narrow and at its least.
  In Jolt only: each answer, and changes that don't fit any more afterward. What 110 keys do in the popup, one after another, with and
  without a filter: the rows, the selection, the filter and what is open the next time.
- **Not checked:** the popup's keys with several repositories.
- **Differs:**
  - Local changes are always stashed, also where the settings say to shelve them, and the texts say so.
  - A tag brought back is the one that was deleted, with its message. IntelliJ makes a new one without it.
- **Missing:**
  - Compare With and pushing tags (disabled).
  - Open Worktree… for a branch that several worktrees have opens one of them, without the dialog to choose.
  - Rebasing a branch that another worktree has: Git's error.
  - "Resolve…" for conflicts of changes that came back, as the conflicts dialog isn't there.

#### Push, pull and update

- **Works:**
  - Push; its Diff opens a diff window. Of a branch, up to a commit, or of a detached HEAD.
  - The Push dialog lists 20 commits, and more after each click on "…". Addresses in them are links. Enter pushes. With several
    commits selected it lists the files of all of them. It remembers where its dividers were.
  - Its target can be changed: a click on the remote lists the others and "Define remote"; a click on the branch, or F2, edits the
    name. Characters that no branch can have vanish while typing, and a name that can't be one is told in a balloon.
  - The name's field suggests branches, the ones pushed to lately first, unless they are what the dialog proposes anyway.
  - "Set upstream" beside the field makes the branch track the new target. The row says "New", "Upstream" or both.
  - A banner warns when the target has commits that the branch lacks, and how many. The dialog asks the remote each time, without
    asking for a password. Commits that aren't fetched yet can be fetched there first: "Fetch" is the main button then, and a small
    window shows git's progress over the dialog. If that fails a row tells why, with "Retry", and pushing is allowed again.
  - If the commits can't be read, as when the target is gone, a row tells why and nothing can be pushed.
  - The banner's links show both branches in the log, or go on to Update Project.
  - Force Push asks first, and tells how many commits it replaces. "Don't warn about this target" is kept for each target.
  - A push of the current branch that the remote rejects asks what to do, and tells how many commits are in the way: merge, rebase,
    or force push where that is allowed. Merging or rebasing pushes again afterwards, and can be made the rule for the future.
  - The notification of a rejected push has "Force push…", or where commits aren't fetched "Fetch and review…", which opens the
    dialog again. A force push never replaces commits that nobody has seen; "Force push anyway" does, after a question.
  - "Commit and Push…" follows the Git page's options for the dialog: always, only for protected branches, or never. Without the
    dialog it asks the remote first, and shows the dialog after all when the branches have diverged. The dialog has a check box
    then, "For Commit and Push to non-protected branches, preview commits before push".
  - Fetch and push show in the status bar with git's progress, and can be cancelled there.
  - A commit too long for the Push dialog's tree scrolls sideways, and the mouse over it shows its end.
  - What an update, a pull or a merge brought is told with the files and commits in it, and "View Commits" shows those in the log. So
    does a push that had to update first. Paths on the Git settings page filter them, and the notification tells how many match.
  - Pull: the branch chosen for each remote; a remote without known branches says so, and ⌘R fetches it from the field.
- **Checked** against the reference:
  - Pull's dialog, lists and tooltip in both densities.
  - The Push dialog's target, light and dark: the field, its suggestions, "Set upstream", the labels, the balloon, a narrow tree, the
    list of remotes. Real pushes: to a new branch, to another one with and without tracking it, to a remote defined there.
  - Its banner, light and dark, in three sizes: diverged, not fetched, after a fetch that failed; its links, the row with "Retry", the
    buttons and their tooltips, also for a protected branch; the window that shows the fetch; the question before a force push. In
    Jolt only: a real force push over someone else's commit, and both links.
  - The question after a rejected push in six variants, the dialog after a commit with its check box, and the notification with its
    help icon and tooltip, light and dark. In Jolt only, with real pushes: each answer, a remote that changes meanwhile, a push
    cancelled halfway, a commit pushed with and without the dialog.
  - The notification of an update, whole, partial and with a filter by paths.
- **Not checked:** the notifications of a merge and of a push that updated, on screen; the field when the focus goes to the changed files; the edges of the window that shows the fetch, on screen.
- **Differs:**
  - Pull's list of remotes is 96 wide after another remote was chosen, 98 in IntelliJ.
  - Escape in the target's field also takes a new tick of "Set upstream" back. IntelliJ then says "Upstream", but sets none.
  - After "Fetch and review…" the dialog looks again whether the target exists. IntelliJ goes on calling a branch "New" that someone
    else has made in the meantime, and doesn't warn of its commits.
  - The window that shows the fetch takes the focus, so that Escape cancels. IntelliJ's waits for a click.
- **Missing:**
  - Edit Source does nothing.
  - A remote's own rules for where to push (`remote.<name>.push` in git's settings) don't change the proposed target.
  - IntelliJ's advanced settings for the check of the remote, for the question before a force push and for `--force-with-lease`; Jolt
    does all three.
  - Pull and update can't be cancelled, nor the update between two pushes.
  - With updating made the rule, a rebase of merge commits isn't asked about.
  - Automatic fetch is saved but never runs.
  - Update always stashes.

#### Console

- **Works** (`workbench/vcs_console.rs`, `console_view.rs`, `jolt-git`'s `console.rs`):
  - The Git window's Console tab, with each command that changes something or talks to a remote, and what git said to it. It comes with
    the first line, isn't selected by itself, and can be closed; the next line brings it back with the last 1000 lines.
  - The options that Jolt gives git and the progress git shows are folded. A click unfolds them.
  - Web addresses are links. The colors of terminal codes.
  - Wrapping long lines, which all consoles share and which is kept; going to the end, where new lines keep the view; Clear All.
  - The menu: Copy, Create Scratch File, Compare with Clipboard, Search with Google, Clear All. ⌘F finds in the text.
  - "Show details in console" in the notifications of errors: of pushes, commits, tags, resets, stashes, and of what can't be aborted.
  - "Show VCS Console Tab" in the popup of the window's arrow.
- **Checked** against the reference, with the same lines printed in both: the text, folded and unfolded, wrapped, scrolled aside, light
  and dark; the buttons' tooltips; the menu with and without a selection, and with nothing in the console; the popup of the arrow;
  closing the tab and its return; finding; typing, which says that the view is read-only. In Jolt only: a real fetch, a push that the
  remote refused and its notification, a click on an address.
- **Not checked:** the console while the Git window floats.
- **Differs:**
  - With two windows on one repository, or on folders in it, the commands of both show in both.
  - An address may have parentheses in it. IntelliJ ends it there.
  - After finding ends, the other places with the found word stay marked, as in every editor.
- **Missing:**
  - The settings page Console (what is folded, how much is kept, the font), and "Fold Lines Like This" (marked in the menu), which
    adds to it.
  - Terminal codes for bold, italic, underlined and crossed-out text, for backgrounds and for more than 16 colors.
  - `file:` addresses as links.

#### Merge and rebase

- **Works:**
  - Merge's and Rebase's dialogs with their options, in the size and layout IntelliJ gives each combination.
  - The help button of `--onto`: a popup with a picture, the link opened by a click or Space, and its menu.
- **Checked** against the reference: every layout of Rebase, dark, light and compact; two wrong fields; the lists with a long branch
  name; the help popup and its button's tooltip.
- **Not checked:** the menu of the popup's link; the popup's edges on screen.
- **Missing:** the conflicts dialog and merge tool (conflicts stay unresolved); `--interactive` in the Rebase dialog.

#### Editing commits

`rewriting.rs` in `jolt-git`; `workbench/commit_editing.rs`, `new_commit_message_dialog.rs`, `interactive_rebase.rs` and
`rebase_todo.rs` in `jolt-workbench`.

- **Works:**
  - Edit Commit Message (F2 in the log, also from the notification of a commit), for any commit of the current branch, below merges
    too. No file is touched. The old message is replaced among the last messages.
  - Drop one or several commits, after a question that "Don't ask again" turns off; the page "Confirmation" turns it on again.
  - Squash Commits: the others go into the oldest one, whose new message a dialog asks for. The log then goes to it.
  - Fixup and Squash Into, also in a file's history: the Commit window gets the message `fixup! …` or `squash! …`, and takes all
    changes if none is ticked. What was written there before goes into the message history. As long as the message begins so, "Commit
    and Rebase…" is behind the Commit button's arrow (⌥⇧Enter), which commits and then opens the dialog of an interactive rebase.
  - Interactively Rebase from Here: a dialog with the commits from the selected one on.
    - Pick, Stop to Edit, Reword, Squash, Fixup and Drop, as buttons, in the menu and by keys; several commits at once.
    - Moving by buttons, keys or dragging. Undo and redo; "Reset" goes back to the start.
    - Messages are edited in the list, by F2 or a double click. ⌘Enter applies one, Escape asks first. The field's lower edge can be
      dragged.
    - The files and details of the selected commits, with comparisons. "View Git Commands" lists what git would get.
    - `fixup!`, `squash!` and `amend!` commits start in their places with git's `rebase.autoSquash`, and branches on the way move
      along with `rebase.updateRefs`.
    - A stop to edit gives a notification with "Continue" and "Abort".
  - The commits after the edited ones are made anew without touching the files, keeping authors, dates and signing. Where that
    doesn't work (conflicts, local changes in the way) git's own rebase does it, with local changes put aside; at a conflict it can be
    continued or aborted. The local changes come back after both.
  - The notification offers "Undo", and "Edit again" for the last commit. It goes once the branch moves or the commits are in a
    protected remote branch.
  - Refused with a reason: commits of other branches or in a protected remote one, merges, and merges between the commits and the
    newest one. The first commit of a branch is changed after a question.
- **Checked** against the reference: the dialogs for a message, for dropping one and two commits and for squashing, the error for a merge
  in between, light and dark; the question for a first commit, light. In Jolt only, in a repository made for it: each action with its
  undo; a drop with local changes in the same file and with a conflict; Undo refused for local changes; the notification that goes
  after a commit from outside; another message for the first commit; dropping without being asked again.
- **Checked** for the rebase dialog against the reference: opened, each action, several commits, the message field and its height, hover,
  speed search, menu, tooltips, the list of Fixup, Git Commands and both questions; three sizes, with the popup of the buttons that don't
  fit; light and dark. Dragging rows is only checked in Jolt, as the reference takes no simulated drag. Carried out in Jolt only: the
  actions at once with Undo, a stop to edit, a conflict that was aborted, local changes in a file it touches and in another, a branch
  that moves along; "Commit and Rebase…".
- **Not checked** on screen: the message dialog's error after the branch has moved, against the reference; signing.
- **Differs:**
  - Drop and Squash are disabled during a merge, a rebase, a cherry-pick or a revert. IntelliJ starts, and git then refuses.
  - Fixup and Squash Into use the Commit window; IntelliJ opens a dialog for that commit.
  - In the rebase dialog, a message is a step that undo takes back, and closing the dialog asks about it, also while it is still being
    typed. IntelliJ loses a message edited by a double click without a question.
  - Backspace in the rebase dialog's speed search edits the search. IntelliJ drops the commit.
  - When there are other commits by the time a rebase starts, it doesn't. IntelliJ asks about an invalid `git-rebase-todo` file.

#### Stash

- **Works:**
  - Stash and the Unstash dialog: apply, pop, reinstate the index, unstash as a branch, drop,
    clear.
  - The dialog: content border, help button, resizing down to its content's minimum (588×329 with
    one stash), the list sized as `JBViewport` sizes it, rows as wide as their HTML label.
  - A cut-off stash row shows whole in a hint (see Expanded item hints).
  - A new file in the place of a removed folder, and new ones in a folder in the place of a removed file, are staged first, as git would
    delete them without having them in the stash. IntelliJ loses them.
  - The Stash dialog's message has the message history (the clock, or ⌃M), and goes into it however the dialog closes. It is
    checked like a commit's message.
- **Checked:** 2,000 random projects (`random_changes` in `jolt-git`): changes stashed, another branch checked out and the changes brought
  back; none are lost, and conflicts are told only where there are some.
- **Checked:** with the Stashes tab turned off in the reference: the dialog's size and layout, and
  the row's hint at 650 wide (focused, after focus moved away, hovered unfocused).
- **Differs:** the stash row's text is drawn up to a device pixel apart (an HTML label's float
  layout); its bold `tt` braces are taller.
- **Missing:**
  - Unstash opens the dialog; IntelliJ opens the Commit tool window's Stashes tab
    (`git.enable.stash.toolwindow`, on by default) and shows the dialog only with it off. No Stash
    tab.
  - View opens a diff window, not IntelliJ's Paths Affected dialog.
  - Unstash conflicts stay unresolved (no merge tool).

#### Patches

`patch.rs` in `jolt-diff`, `create_patch.rs` and `workbench/patches.rs` in `jolt-workbench`.

- **Works:**
  - Create Patch, from the menus of the log's commits, their changed files, a file's history and the staging area; for local changes
    also from the Commit window and the Git menu. Several commits make one patch.
  - The "Patch File Settings" dialog: a file or the clipboard, the base path, a reversed patch, the encoding. The file is named after
    the message, in the folder of the last patch. Wrong values show their error; a file that is there is written over after a question.
  - Added, deleted, renamed, executable, empty and binary files, and last lines without an end. Documents that aren't saved count
    with their text; of a file ticked in part, only that part.
  - Copy as Patch to Clipboard in the Commit window's trees, without the dialog.
  - Afterwards a question offers to show the file in the file manager.
- **Checked** against the reference: the dialog in each state, at its least size, with its popups and list; both questions. The files
  written for an added, changed, moved and deleted text and binary files, a merge, several commits, a reversed patch, and staged,
  unstaged and both changes of a file: the same byte for byte, apart from the points below. In Jolt only: the copies, the choosers,
  dark; git applies the patches (a test).
- **Differs:**
  - IntelliJ also writes each file's encoding, in lines that git skips.
  - Binary files are packed by another library, so that their lines differ; they unpack to the same.
  - A file of which only the old Mac line separators (CR) changed has no patch.
- **Missing:**
  - "Create Patch from Local Changes…" goes straight to the settings, with the selected files or all. IntelliJ first shows a commit
    dialog to choose them in.
  - Apply Patch and Apply Patch from Clipboard; Create Patch in a comparison.
  - The chooser for the file has no title of its own.

#### Changes of single files

`patch_applier.rs` in `jolt-diff`; `change_patches.rs`, `editor_area/patching.rs` and `workbench/applying.rs` in `jolt-workbench`.

- **Works:**
  - Revert Selected Changes and Cherry-Pick Selected Changes, from the changed files of the log's commits: files changed, made,
    deleted, moved and made executable, links and binary files. A text that has changed since keeps what is its own.
  - Get, from there and from a file's history: the file as the commit has it, or gone if it isn't in it.
  - Files that are in the way: a list of what can't be found or is there already, and a question about new files that are there.
    Get asks before it overwrites a changed file.
  - When a file fails, a dialog offers to take back the rest.
  - One Undo for everything, from a changed file or the Project view.
  - Made files are added to git and deleted ones taken out without a question; about moved ones it asks as about any other.
- **Checked** against the reference: the dialogs, light and dark; the notifications; the menu's entries; the files and git's index
  after reverting eight files of different kinds, missing files, files that are there, one of them refused. In Jolt only: taking
  back, undo and redo, links, Get in a history.
- **Not checked:** Windows and Linux; read-only files; repositories in a project opened through a link.
- **Differs:**
  - New and untouched files come as git has them, byte for byte. IntelliJ writes them in the project's encoding and line separators,
    damages binary files that look like UTF-16, and drops the mark that a file can be run.
  - Taking back or undoing brings binary files back too, and leaves git's index alone after a failure.
  - A deleted file makes room for one that moves to its place.
  - The dialog about failed files has no yellow rows; IntelliJ takes them for files outside the project by mistake.
- **Missing:**
  - Merging by hand where a text has no place for a change: the file fails. IntelliJ opens a window with three texts, where the rest
    can also be skipped or everything taken back.
  - Choosing a change list, which IntelliJ asks for without the staging area: Jolt has only one.

#### New, moved and deleted files

`workbench/vcs_listener.rs`, `select_files_dialog.rs` and `editor_area/file_events.rs` in `jolt-workbench`; the page "Confirmation" is
`pages/confirmation.rs` in `jolt-settings`.

- **Works:**
  - After a file is made, copied, or comes back by an undo, a question offers to add it to git; for several files a list to choose
    from. "Don't ask again" remembers the answer, Cancel too, and the settings page can change it.
  - Deleted files leave the index, moved ones are added at their new place. With the staging area both are asked about first, and new
    files are added without their text.
  - A rename that only changes the case of letters, on file systems that ignore it.
  - Files made outside Jolt are added too if the page says so.
  - Not asked about: what git ignores, and files of the project's `.idea` folder.
  - The page's other options: showing the options before an update, coloring folders with changes in the Project view, what happens
    after a patch is created, the gutter's markers.
- **Checked** against the reference: the page, its lists and boxes, on and off; the questions for a new, a deleted, a renamed and several
  files, light, the list also dark; what is in the index afterwards; the gutter's options, each on and off; the colors of folders,
  ignored files and their tabs, light and dark. In Jolt only: undoing a deletion, files from outside, "Don't ask again".
- **Not checked:** projects with several repositories; Windows and Linux.
- **Differs:** with the staging area, IntelliJ also asks whether to delete a folder from git that git doesn't know.
- **Missing:**
  - The page's options that are marked: checking for conflicts with the server, highlighting files
    changed lately, restoring the workspace of a branch, limiting the history.
  - The notification that offers to add files of `.idea`.

#### Cherry-pick

- **Works:** one commit from the log's toolbar or menu, with the cherry-picked-from suffix for
  published commits as the setting says.
- **Missing:** resolving conflicts (no merge tool); several commits at once.

#### Git settings

- **Works:** the Git executable path; the staging area; the cherry-pick suffix; the update method, and updating without asking after a
  rejected push; when "Commit and Push…" shows its dialog; protected branches; the check for incoming commits, in the Push dialog; the
  paths that filter the commits an update brought.
- **Checked** against the reference: the paths' field, light and dark: empty, set, hovered, with the focus and with it on the cross; its
  popups and tooltips, Select in Tree…, and clearing it by the cross. In Jolt only: its keys, a middle click.
- **Missing:** saved but not applied: excluding ignored folders; the warnings about CRLF, a detached HEAD, large files and file names;
  GitHub's protection rules; automatic fetch; the credential helper; the options of the stash view.

## Terminal (`plugins/terminal`)

The terminals run in processes of the worker, see "Terminals and runs" in `docs/remote.md`. The tool window is the same for projects on
this computer and on servers (`crates/jolt-workbench/src/terminal`).

- **Works:**
  - Tabs with the user's shell in the project's folder. New Tab, closing tabs and their menu; the question before a running program is
    terminated. Opening the tool window without tabs starts a terminal.
  - Closing a project or quitting Jolt ends the terminals on this computer. If programs are running, a dialog lists them first. On a server,
    terminals keep running when Jolt quits or disconnects, and closing a project asks whether to keep or end them. The project shows them
    again as tabs when it is opened. "Don't ask again" stores the answer in System Settings.
  - After an update, a restart or a crash of Jolt, terminals on this computer keep running for 5 minutes, and the project shows them again.
  - Colors (16, 256 and RGB) with IntelliJ's minimum contrast, bold, faint, italic, inverse, the kinds of underlines, struck-through text,
    wide characters, input methods and dead keys. The shape, color and blinking of the cursor.
  - Keys as IntelliJ sends them, with the IDE's shortcuts that it allows in terminals. The mouse and the wheel in programs that ask for them.
  - Scrolling by the wheel, the scroll bar, lines and pages; the text follows the output unless it is scrolled up. Older lines are loaded
    from the server when they are shown.
  - Selecting by dragging, words, lines and everything. Copy, Paste, Paste from History, Clear Terminal, the context menu.
  - Copying with OSC 52, the bell, pasting as one text where the shell supports it.
  - Find with Match Case and Regex, in the screen and all of the scrollback, by the terminal's process. New output is searched as it
    arrives. Find Next and Find Previous, also with the focus in the terminal. Switching to or from the alternate screen ends the search.
  - Rename Session. The name is stored by the terminal's process, so it is kept after a restart of Jolt and on other computers.
  - Shell integration for bash and zsh, with IntelliJ's scripts (`crates/jolt-worker/shell`): lines between the commands, a red mark beside
    a failed one. A click in the typed command moves the cursor. While a command runs, the tab has the title that the program set.
  - Links (`terminal/links.rs`): URLs and `file:` addresses are colored and open with a click. Hyperlinks of programs (OSC 8) and paths
    of files and folders are underlined under the mouse and open with ⌘Click (Ctrl+Click elsewhere); a plain click shows a hint with
    "Open", and hyperlinks of programs show their address in a tooltip. Files open at the line and column after the path. Folders of the
    project are selected in the Project tool window, others open in the file manager. The terminal's process looks for the files, relative
    to the shell's folder. Copy URL in the context menu.
  - Local echo (`jolt-terminal/src/predictions.rs`): if the shell answers a key after more than 30 ms, letters and Backspace in a command
    show at once, fainter until the answer. They are only predicted at the end of the command and with shell integration.
  - Open In | Terminal for files and folders; Move Tab Left and Right and Switch Focus to Editor (Find Action, no default shortcuts).
- **Checked** against the reference, light and dark: a sample of colors, styles, wrapped lines, box drawing and wide characters, pixel by
  pixel but for the edges of letters; commands with separators and marks, while one runs, scrolled, after `clear`, with everything
  selected; the search box (identical), the matches, the popup of Rename Session, the entries of the tab's menu
  and of Open In; links under the mouse, with ⌘ held, their hint and the place of their tooltip. In Jolt only: opening links of every
  kind, in wrapped lines and while a program takes the mouse; searching 3,000 lines, options, a wrong pattern, more matches than the limit, a narrow panel; vim, `yes`, resizing, scrolling, selecting, the menu, the question, restarting Jolt
  with several terminals, native key events, clicks in the command and behind it, titles. By tests: the worker's side with `sh`, bash and
  zsh.
- **Differs from IntelliJ:** the question at closing names the running command instead of the tab, if the shell reports it (in bash the whole
  line, where IntelliJ gets its first command); struck-through, curly, double and dotted lines are drawn, where IntelliJ draws none or a plain one; hidden text is
  hidden; after the tool window got higher, older lines fill it, where IntelliJ leaves empty space; in `src/main.rs:1:message` the
  line belongs to the link, and every quoted path in a line is found; a `file:` address with the name of a computer opens the file, where
  IntelliJ opens the browser; the measured delay decides about local echo, where IntelliJ always has it for remote projects and never for
  local ones; Enter isn't predicted; the received part of a command gets its real colors while later letters are still unanswered.
- **Missing:**
  - The chevron with other shells; splitting; opening a terminal as an editor tab.
  - Shell integration for fish (IntelliJ's terminal has none either) and PowerShell; completion; a history of commands per project. With
    Powerlevel10k, IntelliJ's scripts turn themselves off.
  - Links: "Open in" the installed browsers in the context menu; a program's address over several lines is underlined line by line;
    folders of a server outside of the project; `localhost` addresses of servers (step 6 of `docs/remote.md`).
  - Dropping files; rectangular selection.
  - The settings page. Its defaults are used. Copy on selection and Option as Meta are off.
  - The question at quitting when Jolt is quit from the Dock or the user logs out: the terminals end after 5 minutes. The question stays
    open when the programs end by themselves. Background jobs of a shell aren't recognized as running programs.
  - Key releases and the Super modifier for programs with the Kitty protocol.
  - Windows; the systemd service for servers that end a user's programs at logout; the memory of terminals in the usage of a project.

## Other bundled plugins

All in `intellij-community/plugins`, Apache 2.0 unless noted.

### Editing and UI

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `terminal` | Integrated terminal | Todo | |
| `keymaps` | Extra keymaps (Emacs, Eclipse, VS Code and others) | Todo | |
| `color-schemes` | Extra editor color schemes | Todo | |
| `classic-ui` | The old, pre-New UI look | Unsupported | Jolt ports the New UI only (see [deferred features](deferred.md)) |
| `extended-toolwindows-ui` | Horizontal stripes and extra tool window placements | Todo | |
| `editor-tab-grouping` | Groups editor tabs by directory and keeps agent tabs apart | Todo | Relevant to agent workflows |
| `minimap` | Minimap beside the editor | Todo | |
| `editorconfig` | Applies `.editorconfig` properties (indentation, charset, line endings, final newline, trailing whitespace) to the editor, and helps edit `.editorconfig` files | Partial | See [EditorConfig and indents](#editorconfig-and-indents). Editing help is missing |
| `env-files-support` | `.env` files: highlighting, plus completion and usages of variable names in Java, Kotlin, Python and PHP code | Todo | MIT, not Apache 2.0: bundled from adelf/idea-php-dotenv-plugin. Highlighting could come from LSP or TextMate; completion in code needs a language server |
| `copyright` | Inserts and updates copyright notices | Todo | |
| `grazie` | Spelling and grammar checks | Todo | Uses LanguageTool, which is LGPL 2.1: check before porting |
| `emojipicker` | Emoji picker for text input | Todo | |
| `commander` | Two-panel project view | Todo | |
| `macros` | Recording and replaying editor actions | Todo | |

### Code insight

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `lsp.ui` | Settings page for configuring language servers | Todo | Jolt's LSP support needs a page like it. Each language's own logic comes from a WebAssembly plugin (`plugins/`); those for Rust, Go and Python find their servers |
| `peek-definition` | Shows a definition in a popup | Todo | Through LSP |
| `IntelliLang` | Language injection, such as SQL inside strings | Unsupported | Needs PSI; some language servers handle embedded languages |
| `completion-ml-ranking`, `turboComplete` | Machine-learned completion ranking and speedups | Unsupported | Work on IntelliJ's own completion; language servers rank theirs |
| `search-everywhere-ml`, `findUsagesMl`, `ml-local-models` | Machine-learned ranking for search and usages | Unsupported | Models trained on IntelliJ's usage statistics |
| `search-everywhere-lucene` | Lucene-indexed Search Everywhere tabs | Unsupported | Experimental upstream; Jolt searches files directly and gets symbols from LSP |
| `xray` | X-Ray mode for inlay hints | Todo | With inlay hints |
| `textmate` | TextMate grammar highlighting | Replaced | tree-sitter grammars (`jolt-syntax`) |
| `jsonpath`, `xpath` | Evaluating JSONPath and XPath expressions | Todo | |
| `webp` | WebP images | Partial | [Image viewer](#image-viewer), including animation |
| `java`, `kotlin`, `groovy`, `properties`, `sh`, `restructuredtext`, `htmltools`, `lombok`, `javaFX`, `compose`, `java-i18n` | Language and framework support | Replaced | Language servers through LSP |

### Markdown

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `markdown` | Highlighting, folding, structure, and navigation and checks for links | Replaced | A Markdown language server (such as Marksman) and the TextMate grammar |
| `markdown` | Preview beside the editor, kept in sync while typing | Todo | Upstream renders it in JCEF (Chromium); Jolt needs a native renderer or a web view |
| `markdown` | Typing in lists, quotes and tables | Ported | See [above](#markdowns-lists-quotes-and-tables) |
| `markdown` | Formatting actions, header typing help | Todo | |
| `markdown` | Table editing: formatting, row and column actions | Todo | |
| `markdown` | Table of contents generation | Todo | |
| `markdown` | Code fences highlighted in their own language | Ported | By `jolt-syntax`, for the bundled languages |
| `markdown` | YAML and TOML front matter | Todo | |
| `markdown` | Pasting and previewing images | Todo | |
| `markdown` | Running commands from code fences in the preview | Todo | |
| `markdown` | Export to HTML, PDF and Word | Todo | |
| `mermaid` | Mermaid diagrams in the preview | Todo | Rendered in JCEF upstream |

### Data formats

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `json` (top-level `json/`) | JSON, JSON5 and JSON Lines editing | Replaced | A JSON language server |
| `json` | JSON Schema validation and completion, the SchemaStore catalog and schema mappings | Todo | JSON and YAML language servers support schemas; Jolt needs the mappings settings page |
| `yaml` | YAML editing, key paths and schema validation | Replaced | A YAML language server (such as yaml-language-server) |
| `toml` | TOML editing | Replaced | A TOML language server (such as Taplo) |
| XML (top-level `xml/`) | XML and DTD editing | Partial | Colors, folding, Enter and [tags](#tags) by tree-sitter; the rest from an XML language server |

### Version control

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `github`, `gitlab` | Pull and merge request integration | Todo | |
| `git-modal-commit` | The older modal commit dialog | Todo | The non-modal Commit tool window is ported |
| `hg4idea` | Mercurial | Todo | |
| `svn4idea` | Subversion | Todo | |

### Build, run and test

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `gradle`, `maven`, `ant` | Build tool integration | Todo | Project import may come from language servers; running tasks needs run configurations |
| `junit`, `testng` | Test runners and results | Todo | Needs run configurations |
| `coverage` | Code coverage | Todo | |
| `execution-multilaunch` | Running several configurations together | Todo | |
| `java-decompiler` | Decompiles class files | Todo | |
| `ByteCodeViewer` | Shows Java bytecode | Todo | |
| `jshell` | Java REPL console | Todo | |
| `stream-debugger` | Visualizes Java stream chains while debugging | Todo | Needs a debugger |
| `compilation-charts` | Build profiling charts | Unsupported | Tied to IntelliJ's own JVM build |
| `ui-designer` | Swing GUI designer | Unsupported | Designs Swing forms for Java apps |
| `devkit` | IntelliJ plugin development | Unsupported | Jolt doesn't run IntelliJ plugins |
| `eclipse` | Eclipse project import | Unsupported | Build tools and language servers own project configuration |

### Agents, automation and remote

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `mcp-server` | Exposes IDE tools to agents through MCP | Todo | Central to agent workflows |
| `remote-control` | Opens projects, files and settings through a local REST API | Todo | |
| `configuration-script` | Configures the IDE from YAML or JSON files | Todo | Experimental upstream |
| `settings-sync` | Syncs settings between machines | Todo | Upstream syncs through a JetBrains account; Jolt would need its own |
| `tasks` | Issue tracker integration and task contexts | Todo | |

### Learning and help

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `tips-of-the-day` | Tips shown at startup | Todo | |
| `ide-features-trainer`, `git-features-trainer` | Interactive lessons | Todo | |
| `built-in-help` | Offline help | Todo | |

Libraries and test runtimes (`pty4j`, `jna`, `jcef`, `junit*_rt`, `maven-server-api`,
`repository-search` and similar) are left out: they support other plugins. So is `space`, for the
discontinued JetBrains Space.

## Closed-source features

Some JetBrains features aren't in `intellij-community`: those of the paid editions (IntelliJ IDEA
Ultimate and the other commercial IDEs), and plugins JetBrains ships without source. Jolt ports only
from `intellij-community`, and the paid products must not be studied to design Jolt's own versions
(see [CONTRIBUTING.md](../CONTRIBUTING.md#licensing)). Any equivalent has to be designed
independently or built on open-source code, and is tracked here without describing the closed
version.

| Area | Status | Notes |
|---|---|---|
| Database tools and SQL | Todo | Needs an independent design |
| Docker: containers, images, Dockerfile and Compose | Todo | Needs an independent design; the open-source Docker connection is listed under the platform. Dockerfile highlighting could come from LSP or the `textmate` bundle |
| Kubernetes | Todo | Needs an independent design. Helm template support in the `yaml` plugin is open source |
| OpenAPI specifications | Todo | Needs an independent design. Open source upstream: JSON Schema validation (`json`) and OpenAPI file detection in `yaml`, which only suggests the paid plugin. Language servers with schema support cover validation and completion |
| Web and JavaScript frameworks | Replaced | Language servers through LSP |

## Third-party plugins

| Plugin | License | What it is | Status | Notes |
|---|---|---|---|---|
| IdeaVim | MIT | Vim emulation | Todo | |
| Rainbow Brackets | Proprietary | Colors matching brackets by nesting depth | Todo | Can't be ported: its license forbids derivative works. Needs an independent design |
| .ignore | Apache 2.0 | `.gitignore` and other ignore-file support | Todo | |
| AWS Toolkit | Apache 2.0 | AWS resources, Lambda, CloudFormation and the Amazon Q assistant | Todo | Published by AWS (aws/aws-toolkit-jetbrains) |
