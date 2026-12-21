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
Settings pages without content; the rows below list what doesn't work.
Disabled controls carry the mark when they are disabled because Jolt lacks what they do, and the
menu bar's unported items end with "(unported)".

## Platform

`intellij-community/platform`, Apache 2.0.

### Frame and UI

| Feature | What it is | Status | Notes |
|---|---|---|---|
| New UI and Islands themes | The default look: themes, icons, frame layout | Partial | All 9 bundled themes load, but the non-Islands ones (Dark, Light, Darcula) still get rounded island panels; IntelliJ draws islands only when the theme asks for them. View > Appearance > Theme lists only the two Islands themes |
| Actions, menus and keymaps | Action system, main menu, context menus, shortcuts | Partial | Menus come from IntelliJ's action groups, with the texts actions override for each place (`<override-text>`). The Project view, editor, editor tab, gutter, Commit tree, Git log, tool window (gear, header, tab) and stripe menus were compared with the reference build's: they list its entries, apart from those of plugins Jolt replaces (Java's Analyze and Copy Classes, Kotlin Script) and file types it knows (Override File Type where the reference offers Associate with File Type for `.rs`). Gaps: Repair IDE on File is missing from the Project view menu; titled separators (Configure Local Changes' "Display as") show as plain lines; Add to .gitignore, Mark Directory As and Checkout Revision are listed but marked. Where Jolt knows a language the reference treats `.rs` as plain text, so these differ until language support decides them: the editor's Refactor This and Rename, Reformat Code and Optimize Imports on files, Safe Delete on folders, and the gutter's breadcrumbs placement. The main menu doesn't list the groups IntelliJ fills when they open (Recent Projects, Tool Windows, Status Bar Widgets), nor File > New (IntelliJ IDEA's own customization, `NewElementInMenuGroup`, not the platform's); shows actions IntelliJ hides there (View's Quick Documentation and the Switcher fallbacks, Edit's Copy Paths and Copy as Plain or Rich Text, Refactor's Extract/Introduce); and keeps texts their `update` changes there (Enter Presentation Mode, Zoom IDE's current scale). Its Build menu stays hidden as the platform's does: its actions are the Java plugin's. About 116 of 494 main menu items can be enabled (Help, Run, Refactor and Tools none). Some actions that work from shortcuts show disabled in the menu (Rename, Annotate). Native macOS menu bar only: no menu button on Linux and Windows. 2 of 10 keymaps bundled, and the macOS keymap is used on every OS. The Keymap page is a simplified list: no keymap chooser, one shortcut per action, no search by shortcut |
| Popup windows | The windows of heavyweight popups and undecorated dialogs | Partial | Search Everywhere, the branches popup and its menus, list popups (the Git dialogs' Modify Options among them), validation popups and message dialogs are windows of their own styled as JBR styles IntelliJ's (`WindowRoundedCornersManager`): borderless with the system's shadow, rounded to `PopupMenu.borderCornerRadius`, and in a dark theme the popup's border on the window itself, the content's left out. Checked on screen against the reference build, the Checkout message dialog among them. The reference's windows were compared while it was in the background, so its popups weren't key; Jolt's key popups show macOS's brighter key-window rim on the border (`47494F` against `43454B` on Search Everywhere), unchecked against the reference when active. On Windows 11 the rounded corners and border color IntelliJ asks DWM for aren't ported, and light themes' chrome is unchecked. |
| Message dialogs | `Messages` dialogs as `AlertMessagesManager` shows them | Partial | Icon, title, wrapped message, "do not ask" check box and buttons, sized and placed as `AlertDialog` does: options keep their bundles' mnemonics, which size the buttons (`jolt_ui::mnemonic`), and the dialog widens to its buttons. The Checkout alert and the Remove Remote question (over the Git Remotes dialog) match the reference on screen, placement included, focused buttons (`getPreferredFocusedComponent`'s choice, Tab, Space, Enter on the default button) too, but for glyph antialiasing. The help button is unported. Measuring a character the font lacks in the platform's substitute font is ported for macOS only. The File Cache Conflict and Move confirmations aren't ports: their texts and options aren't IntelliJ's. |
| Text fields | Single-line fields and search fields | Partial | `JTextField` as IntelliJ has it under Darcula. Keys go first to the keymap's editor actions that work in text components (`TextComponentEditorAction` through `TextComponentEditorImpl`): word moves and deletes by the editor's rules (Alt+arrows stop at a word's end going right, Alt+Backspace and Alt+Delete delete a selection first), line and text ends, Backspace, Delete Line (Cmd+Backspace), Cut Line End (Ctrl+K), Toggle Case, and Copy and Cut, which take the whole line without a selection; then to the look and feel's input map (Aqua's on macOS, read from the reference, Basic's elsewhere), where Page Up and Down move nothing and Shift with them selects to the start. Undo and redo go one change at a time, as Swing's `UndoManager` keeps them (typing over a selection is two), with `DefaultCaret`'s caret after an undone or redone change. A double click selects a word by the JDK's word iterator (letters joined across a dash, connector, apostrophe, quote or full stop; digits across a comma or full stop; signs around numbers), a triple click the line. The caret blinks every 500 ms and shows at each move, the text scrolls to keep the caret in view, the text cursor shows, composed text is underlined, the selection hides without the focus, and the pointer hides while typing (`MacUIUtil.hideCursor`). An owner that handles keys itself (a popup's list, Search Everywhere, speed search, the find bar) claims them before the field's input map. Search fields show the hand over their clickable icons. Checked against the reference build with 47 keys in turn and double clicks on 29 texts, comparing the text, caret and selection after each. Not ported: the search history popup and Alt+Up and Alt+Down through it, field tooltips, camel-hump word moves, the kill ring actions, and the reference's word iterator for scripts it treats apart (ideographs, kana). |
| Keyboard focus | Focus rings, Tab order and keys on controls | Partial | Text fields, combo boxes, tables, trees, buttons, option buttons and check boxes take the focus; Tab and Shift+Tab move it through a dialog in layout order. Buttons and check boxes show Darcula's focus ring or focused icon while their window is active, Space presses or toggles them, a press focuses them, and Enter (Ctrl and Cmd+Enter on macOS) stays the default button's. Dialogs focus their preferred component, else the default button. Checked against the reference on the Checkout alert and the New Branch dialog. Unchecked: where IntelliJ makes a button unfocusable (`setFocusable(false)`) Jolt's still takes the focus, radio groups' arrow keys aren't ported, and an editor field's text shifts by a fraction of a pixel. |
| Help tooltips | The tooltips of buttons, stripe buttons and status widgets | Partial | A port of `HelpTooltip`: its delays (shown after 500 ms, at once on stripe buttons; hidden 150 ms after the pointer leaves, or after 10 s), placement beside its owner or below the pointer, fitted to the screen, title, shortcut and description with IntelliJ's wrapping at `HelpTooltip.maxWidth`, and multiline insets and corners. Each tooltip is a window of its own, as IntelliJ's heavyweight popup is, so it opens past the frame's edges and over popups; it paints the outline and shadow the system draws for IntelliJ's. Buttons take their text and first shortcut from their action. Checked against the reference build, position and pixels, on the Project header, the Commit view, the Git log, the Git tool window's header, the main toolbar, the stripes, the editor tabs, the status bar, Search Everywhere's header, the branches popup, Find in Files' field, the line status popup, the diff viewer's toolbar, the editor's find bar and the Rollback, Push and Stash dialogs. The diff gutter's arrows and other gutter icons have none. Links show below the description (the Regex option's "Show expressions help", whose help popup isn't ported) and keep the tooltip up while the pointer is over it, as `OverTipMouseListener` does; that last part is unchecked, as the debug port's synthetic pointer can't stay in a tooltip's window. HTML titles and the `masterPopupOpenCondition` of popups other than a drag are not ported. |
| Main toolbar | Project, branch and run widgets | Partial | The project and branch widgets work. The right-click menu lists IntelliJ's entries (Customize Toolbar…, Add Action to Main Toolbar, Change Project Color, Set Custom Project Icon…, Show Project Gradient), none working yet. The settings menu enables only Settings and Theme. The run widget opens its popup but Current File does nothing; running isn't ported |
| Tool windows | Stripes, islands, docking, floating, drag between stripes | Partial | Only Project, Commit and Git have content; the others are empty and marked. The header's toolbar stays while its popup shows. The gear menu and the header's, content tab's and stripe button's right-click menus list IntelliJ's entries: View Mode has Dock Pinned and Float working, Dock Unpinned, Undock and Window marked; Move to (with its icons) and Hide work; Speed Search for the other tool windows, Maximize Tool Window, Show Tool Window Names, Help, and the Commit and Git tool windows' Show on Double-Click and Configure Local Changes are marked. Any tool window floats (`FloatingDecorator`) with its full header, which on macOS sits in the title bar row and moves the window, plus the Dock button. Like the frame's own dialog, it is a normal window that comes above the frame when the frame activates (macOS only so far). Hiding or closing it keeps it floating, and it reopens at its remembered bounds, which persist. Gaps: the header leaves IntelliJ's fallback gap for the window buttons (78) where the reference's runtime reports 84, so the title sits 6 pixels further left. On Windows IntelliJ draws its own frame (undecorated, with resize borders), which isn't ported. Stripe buttons and headers drag as IntelliJ's do (`ToolWindowDragHelper`), checked pixel by pixel against the reference mid-drag and after the drop: the button's image follows the pointer, the stripe opens a slot (the split half's dashed placeholder below a drop-only separator), the docking area lights up with a "Move to …" tooltip, and the drop moves the tool window to that side and place, kept across restarts; dropped away from the stripes it floats. Gaps: dragged away from the stripes the image stays the button's, where IntelliJ shows the tool window's thumbnail; the More button can't be dragged to the other side; Escape doesn't cancel the drag; the system rounds windows' corners with continuous curves where Jolt's are circular, a few pixels apart. A floating tool window can't be dragged onto a stripe. Stripe buttons' tooltips show the tool window's shortcut as IntelliJ's do, but at the pointer, where IntelliJ puts them beside the button (as with every help tooltip, which Jolt places where gpui does). Sizes are saved per side, not per tool window |
| Status bar | Widgets, breadcrumbs, encoding and line separator | Partial | Position (opens Go to Line), line separator, encoding and read-only (toggles the lock) work, in detached windows too; a comparison tab has no widgets, as it isn't a text editor. The breadcrumbs show the selected tab's file, a comparison's current side (a revision by its name alone, as it is outside the project), with icons only on the module and the file (`NavBarItemComponent.effectiveIcon`); IntelliJ's follow the focused component, a tree's selected file too, which isn't ported. The frame's title is the project's and the selected tab's (`ProjectFrameHelper.updateTitle`). The indent widget always shows 4 spaces and can't be clicked. Breadcrumbs can't be clicked. The right-click menu lists Status Text, the Navigation Bar's place and the widget toggles, none working yet. No background progress |
| Notifications | Balloons for events and errors | Partial | Balloons work, raised only by Git. Balloons past the visible maximum are dropped. The Notifications tool window is empty and the balloon's Settings opens an empty page |
| Recent projects | Opening and switching projects | Partial | Recorded and listed in the project widget. The last project isn't reopened at startup. No recent projects in the File menu, Close Project, Manage Projects or removing entries |
| Compact mode | Denser toolbars, tabs and tool windows | Partial | Applied with the theme's compact values, the main toolbar's height and the Islands tab offsets, including tabs at a side. Not yet where Jolt lacks the component: tool window names on stripes, update badges, editor notification panels |
| UI font | Custom UI font and size | Ported | |
| Sync theme with OS | Switching between light and dark with the system | Partial | Syncing works, but the preferred light and dark themes can't be chosen |
| Tree indent guides and smaller indents | Tree appearance options | Ported | |
| Widescreen tool window layout | Side tool windows span the full height | Todo | The option is in Settings but not applied |
| Tool window names and stripes | Showing names under stripe icons, hiding stripes | Todo | The options are in Settings but not applied |
| Project colors and full path in title | Toolbar tint per project, full path in the window title | Todo | The options are in Settings but not applied |
| Different tool window background | Separate background for tool windows | Todo | The option is in Settings but not applied |
| Zoom IDE | Scaling the whole UI | Todo | |
| Switcher | Ctrl+Tab popup of files and tool windows | Todo | |
| Zen, distraction-free and presentation modes | Alternative frame layouts | Todo | |
| Welcome screen | Project list before a project is open | Todo | |

### Editor

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Text editing | Typing, selection, undo, clipboard | Partial | Plain text only. Home doesn't go to the first non-blank character first (Smart Home). Tab size is fixed at 4 and Tab always inserts spaces. Trailing spaces are never stripped on save. No Transpose, Fill Paragraph, Convert Indents, Cut to Line End, Start New Line Before, Scroll to Center or Match Brace |
| Multiple carets and column selection | Editing several places at once | Partial | Shift+arrows, word and page moves, Move Line, Sort Lines and Extend Selection drop all but one caret. No Alt+drag or middle-button column selection, and no Add Carets to Ends of Selected Lines |
| Find and replace | Search bar in the editor | Partial | Preserve Case works, word by word. The new line, Filter and More buttons do nothing. No In Selection, Find All, Select All Occurrences or Find Word at Caret. Regular expressions use Rust's `regex`, so lookaround and backreferences differ |
| Folding | Collapsing regions | Partial | Manual folds only, not saved. No fold markers in the gutter. The Expand to Level items are disabled; no recursive or block folding |
| Soft wraps | Wrapping long lines | Partial | A per-editor toggle, not saved. Markdown and text files don't open wrapped. No wrap indent or soft wrap settings. Turning it on copies the whole document |
| Indent guides, whitespace and sticky lines | Editor decorations | Partial | Indent guides don't highlight the caret's block. Sticky lines are based on indentation, not IntelliJ's code structure; they are off by default, can't be clicked, show no line numbers, are hidden with soft wraps or folds, and have no settings |
| Line operations | Move, duplicate, join, sort and change case | Ported | Transpose, Fill Paragraph and Convert Indents are under Text editing |
| Clipboard history | Paste from earlier copies | Partial | No type-to-filter in the list, and the preview is plain text, not an editor |
| Extend Selection | Grow and shrink the selection | Partial | Word, line, paragraph and file only; IntelliJ's plain text rules also select sentences, bracket and quote contents and the trimmed line. Syntax-aware selection needs LSP selection ranges |
| Editor tabs and splits | Tabs, preview tabs, pinning, splits, detached windows | Partial | The tab menu works. No Next and Previous Splitter, Maximize Editor in Split, Stretch Split or Tab List. Settings has 6 of IntelliJ's tab options. Detached windows have a tab strip, status bar and drag back to the project, but hold a single tab: other tabs can't be dropped in and they can't be split. Only closing, saving, encoding, pinning, Go to Line and Copy Reference are handled there |
| Encodings and line separators | Detecting and preserving file encodings and separators | Partial | UTF-8 and UTF-16 only: Latin-1 and Windows-1252 files open as binary. Changing either always converts and saves; no Reload in another encoding or File Encodings page. The File menu's separator and BOM actions are disabled |
| Saving and recovery | Saving, external change detection, crash recovery | Partial | Saving follows `FileDocumentManagerImpl`: a file changed on disk is refreshed before its save; a changed file reloads its document, or, with unsaved changes, queues `ConflictResolverDialog` (Load File System Changes, Keep Memory Changes, Show Difference), which vetoes saves until answered; a deleted file's editors close. Synchronize saves first. Save errors show the Cannot Save Files dialog, which IntelliJ's default asynchronous writes never reach (see `docs/fork-candidates.md`), so it is unchecked against the reference. The conflict dialog matches the reference on screen; Show Difference's dialog isn't sized to its viewers (only `getDefaultDiffPanelSize`), so it is narrower than IntelliJ's; its viewer is the side-by-side one, unchecked there. Saving when the window loses focus also saves when one of Jolt's own dialogs takes it. The recovery journal is Jolt's, not IntelliJ's: a recovered document is saved only explicitly, through the conflict dialog when the file differs. Error texts are Rust's, not Java's |
| Scratch files | Files outside the project | Partial | The Scratches pane and scratch from selection work. New Scratch File is not handled, scratches are always plain text with no language chooser, and there are no scratch buffers |
| Large file viewer | Read-only paged viewer above 20 MB | Todo | Editor already marks such documents |
| Live templates | Expandable code snippets | Todo | |
| Editor context menu | Right-click menu in the editor | Partial | Generate opens an empty popup and Show Context Actions offers only scratch from selection. Go To, Refactor and Local History are submenus with every item disabled. The Git submenu acts on the editor's file as the Project view's does |
| Gutter menu | Right-click menu in the gutter | Partial | Annotate, Add Bookmark, Soft-Wrap and the Appearance toggles work. Add Mnemonic Bookmark, Configure Soft Wraps, Gutter Icons settings and the breadcrumbs choices are disabled. No breakpoint items, as there is no debugger |
| Editor settings | Editor, appearance and font pages | Partial | Saved but not applied: smooth and animated caret, method separators, highlight selection occurrences, end highlighting at text end, letter spacing. No Editor > General page (Smart Home, soft wrap masks, trailing spaces, virtual space). View > Active Editor items are disabled and there is no font zoom |
| Inlay hints | Inline type and parameter hints | Todo | Through LSP |
| Image viewer | Opening images in the editor | Todo | |

### Navigation and search

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Search Everywhere | Go to File, actions and other contributors | Partial | Files (by name) and actions work, in the All, Files and Actions tabs; Find Action (⇧⌘A) opens the Actions tab and runs the chosen action. Actions come from the main menu only, with their menu path and shortcut, disabled ones greyed. Classes, Symbols and Text return nothing. Switching tabs doesn't search again. Preview, Filter, Open in Find Window, the scope chooser and history do nothing; Include non-project items is ignored |
| Go to Line | Jump to a line and column | Partial | An input popup, not IntelliJ's dialog; no relative `+N`/`-N`. Clicking the caret position in the status bar opens it |
| Find in Files | Project-wide text search and replace | Partial | Project, Directory and Open Files scopes only, with no directory browser or custom scopes. No Find tool window, so results can't be opened there. No mask exclusions, context filter or pinning. The preview has no highlighting. The search field is a `SearchTextArea` as IntelliJ's (history at the left, New Line before the options, which shows but doesn't work: multiline search isn't ported), shared with the editor's find bar, which lays it out as `setIslandsEnabled` does. Its rings are painted as Java2D paints `DarculaTextBorder.paintDarculaSearchArea` and `DarculaNewUIUtil.paintComponentBorder`; form text fields, combo boxes and the tag and merge dialogs' message areas still draw theirs with gpui's rounded borders, whose corners' antialiasing differs from Java2D's (move them onto `jolt_ui::darcula`). |
| Recent files and locations | Navigation history, Back and Forward | Partial | Recent Files and Recent Locations are plain lists, without the Switcher, code snippets or changed-only filter. Back and Forward positions don't follow edits. No Last Edit Location or Recent Changed Files |
| Bookmarks | Line and file bookmarks | Partial | Line bookmarks only, not drawn in the gutter. No mnemonic or file bookmarks, descriptions or lists, and the Bookmarks tool window is empty |
| Project view | Project tree, nesting, compact folders, file operations | Partial | The header and gear menu work; Expand opens the selection level by level as IntelliJ's tree does. Several files can be selected with Cmd and Shift clicks, and Delete takes them all; Copy, Cut, Move, Compare and the other menu actions still take only the clicked file, and Shift with the arrow keys doesn't extend the selection. Rename (⇧F6) and Delete (Delete, Backspace) work from the keyboard. Copy To, Move To and Compare With take a typed path instead of a file chooser. No drop from outside the app. Find Usages, Reformat, Local History, Apply Patch and most of the Git submenu are disabled Copy, Move, Compare With and comparing folders aren't ports: they use Jolt's own path popups and a list of differing files, and a drop asks Jolt's own "Move X to Y?". IntelliJ shows `CopyFilesOrDirectoriesDialog` and `MoveFilesOrDirectoriesDialog` (whose target field, `TextFieldWithHistoryWithBrowseButton`, and folder chooser aren't ported), a file chooser for Compare With, and the folder comparison window (`DirDiff`) |
| File structure | Structure popup and tool window | Todo | LSP document symbols |
| Go to declaration, symbol and usages | Code navigation | Todo | Through LSP |

### Code insight

| Feature | What it is | Status | Notes |
|---|---|---|---|
| PSI and indexes | Language model behind highlighting, completion and refactorings | Replaced | Language servers through LSP instead |
| Syntax highlighting | Coloring code by language | Todo | LSP semantic tokens, mapped to color scheme keys |
| Semantic highlighting | Giving each local variable and parameter its own color (`RainbowHighlighter`) | Todo | From LSP semantic tokens |
| Completion, diagnostics and quick fixes | Code insight in the editor | Todo | Through LSP |
| Problems tool window | Diagnostics for the file and project | Todo | The empty tool window exists |
| Refactorings | Rename, extract and others | Todo | LSP code actions and rename |
| Reformat Code | Formatting a file or selection | Todo | LSP formatting |
| Structural editing | PSI-based actions such as syntax-aware Move Statement | Unsupported | Needs PSI; revisit per action when servers expose the data |
| Indexing and cache management | Index status and Invalidate Caches | Unsupported | Language servers manage their own indexes |
| Project Structure | SDK and module configuration | Unsupported | Build tools and language servers own this |

### Version control

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Diff | File, folder, clipboard, selection and VCS comparison | Partial | The side-by-side viewer is a port of `SimpleDiffViewer`: an editor for each side (the left one mirrored, its scroll bar, error stripe and status icon on the left and its gutter on the right), the changes from `jolt-diff` with adjoining blocks squashed, their line and word highlights, gutter markers and separators from `DiffDrawUtil`, the `DiffSplitter` divider joining each change's lines with `DiffDividerDrawUtil`'s curves, and each side's title (`DiffContentPanel`: the lock of a read-only side, the revision and the file's path). The editors' error stripes mark the changes (`drawErrorStripeMarkers`), and their status panel is the small icon a diff editor has, the hollow `InspectionsOKEmpty` on a side that isn't a project file. Checked pixel for pixel against the reference on the Commit view's diffs, at the top and scrolled through a long file, wide and narrow: the titles, gutters, line numbers (`DIFF_LINE_NUMBERS_COLOR` on the changes), backgrounds, stripes and status icons match, the divider's sloped curves differ by antialiasing, and the text has no syntax colors. The sides keep scrolled together (`SyncScrollSupport`) and the divider is dragged as `JBSplitter`'s; the wheel over it scrolls the right side. A side that shows an open file's document follows it both ways and can be edited; a local file that isn't open in an editor shows read-only, as Jolt keeps documents only in its tabs, where IntelliJ edits the file's document and saves it later; the arrows in the gutters copy a change to a side that can be changed (`replaceChange`), as one undo step of that side. Previous and Next Difference go by the current side's caret (`PrevNextDifferenceIterableBase`) and the viewer opens at its first change. Not ported: the gutter arrows' tooltips and their Ctrl variant (append), the Commit view's inclusion check boxes (shown, marked), collapsing unchanged fragments, the editors' syntax highlighting, the "too big to compare" notification, and the selection's own document when comparing the clipboard with a selection (the selection shows as a read-only text). Show Diff works from the Commit window, the staging area, the Git Log, the Git submenu and, in a window of its own, the Push and Rollback dialogs. Compare Previous and Next File move between the changes, with a file counter. No Go to Changed File popup, unified view, whitespace or highlighting options or settings. The folder comparison is a list, not a diff panel. The header is IntelliJ's (`DiffHeaderToolbarPanel`, an island in Islands themes), checked pixel for pixel with its tooltips: Previous and Next Difference, which go on to the next file on a second press past the last change (the "Press again" hint isn't shown, and a previous file opens at its first change rather than its last); Jump to Source, which opens the right side's file at the current side's caret line (not from a diff window, which has no editors); Compare Previous and Next File, which move over every file of the Commit view while the Go to Changed File link counts the file's group, as IntelliJ does (the link's popup isn't ported); the status with the commit inclusion count (fixed when the diff opens); and the side-by-side and unified switch and the settings, of which the unified viewer, the settings and the collapse toggle aren't ported. Narrow, the header's toolbar hides its last actions behind the expand icon, as IntelliJ's does. Plain themes' header doesn't follow its height referent. Each comparison opens in a tab of its own, after the current one (`ChainDiffVirtualFile` through `DiffEditorTabFilesManager.showDiffFile`), named by its request's title, shortened as IntelliJ shortens diff tabs. The Commit view's changes (or staging area) and the Git log's changes each have a diff preview (`EditorTabDiffPreview`): one tab, named "Commit: file" or "Repository Diff: file" (`getEditorTabName`), opened by a double click, Enter or Show Diff (`SHOW_EDITOR_PREVIEW_ON_DOUBLE_CLICK`, on by default), which follows its tree's selection and changes while it is open, and which Escape closes, giving the focus back to the tree (`returnFocusToTree`). Show Diff in New Tab opens a tab of its own. Checked against the reference: the tab row, the frame's title and the status bar for the log's preview, the Commit view's preview as its selection moves, both open at once, Escape, and the Git submenu's Show Diff. Not ported: splitting a comparison tab into another group, emptying a preview whose tree has no changes left, the tree's selection following the preview's Compare Previous and Next File, Jump to Source from a revision (IntelliJ opens the current file at the line `Diff.translateLine` maps it to: `DocumentContentBase.MyNavigatable`, keeping the caret's column, which Jolt drops on the local file too), and the one-sided viewer of an added or deleted file (`SimpleOnesideDiffViewer`). The Git submenu's Show Diff compares with `HEAD`, where IntelliJ takes the file's last commit (`GitDiffProvider.getCurrentRevision`), titled by its hash alone, and shows no files navigation. |
| Annotate | Blame in the editor gutter | Partial | Toggling and the gutter work. No hover tooltip, no click to open the commit and no annotation popup (close, options, Show Diff, Annotate Revision) |
| Gutter change markers | Changed-line markers and rollback in the gutter | Partial | Added, modified and deleted lines are marked against `HEAD` as the document changes, matching IntelliJ's New UI markers. Clicking one opens its popup: previous and next change, Rollback Lines, Show Diff and Copy over the old lines, and without the staging area the changelists group and the "Commit this change" field, checked pixel for pixel with their tooltips. The field commits the range alone (the base with only this range applied, through an index read from `HEAD`, other staged files left out and staged), with Amend (the last commit's message swapped in, selected) and ⌘⏎; it widens as it takes the focus, moves its actions under a long message, keeps its message between popups (not across restarts, as IntelliJ's workspace keeps it), and the result shows in IntelliJ's balloon, whose Edit Commit Message link isn't ported. The changelists group does nothing: Jolt has no changelists. The popup is a hint in the frame, as IntelliJ forces it lightweight, and closes as IntelliJ's does: on Escape, a press in the editor, an edit, a caret, selection or scroll change, or another tab. A marker widens by 3 pixels to the left while the pointer is over it in the marker area. The popup's old lines have no syntax or word highlighting and no right-click menu (Highlight Words); Show Diff opens the file's diff at its first change, not this one. No separate staged and unstaged markers with the staging area, and no marks in the error stripe. The Commit view's own commits don't show the commit balloon yet. |
| Merge conflicts | Three-way merge tool | Todo | Merges and rebases stop at conflicts |
| Changelists and shelf | Grouping and setting aside changes | Todo | |
| Patches | Creating and applying patches | Todo | |
| File history | A file's commits | Todo | |
| Local History | Revision browser and rollback of local changes | Todo | Deferred; may become agent checkpoints |

### Environments and remote

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Execution environments (Eel) | One API for processes and files on local, WSL, Docker and remote machines (`platform/eel*`) | Todo | A possible base for Jolt's remote development |
| Docker connection | Talking to Docker through its CLI (`platform/container-engine`) | Todo | The engine only; the Docker UI isn't open source |
| WSL | Projects inside the Windows Subsystem for Linux | Todo | Windows only |
| Remote development utilities | `platform/remoteDev*` | Todo | Only parts are open source; check before porting |

### Run and debug

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Run configurations | Running programs and tasks | Todo | |
| Debugger | Breakpoints, stepping and variables | Todo | |
| Run Anything | Running a command from a popup | Todo | |

### Settings

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Settings dialog | Settings tree, pages and search | Partial | 6 of 61 pages work (Appearance, Editor Appearance, Font, Tabs, Keymap, Git); the rest are empty. Search leaves out Keymap. The help button does nothing. Appearance: 16 of 18 options are saved but not applied, the zoom and antialiasing choices aren't saved, and Background Image and the color scheme gear do nothing |

## Git (`plugins/git4idea`)

Apache 2.0.

| Feature | What it is | Status | Notes |
|---|---|---|---|
| Commit | Commit tool window, with or without the staging area | Partial | Commit, Commit and Push, Stage, Unstage, Rollback, Show Diff and Jump to Source work. Shelve and View Options in the Changes toolbar do nothing. The commit options gear, the amend commit link and message history do nothing or are disabled. No Stash tab, partial staging or before-commit checks. An empty commit gives no feedback. Found while comparing the whole window, not yet looked into: in the default layout at 1280×1000 the Commit tool window sits 5 px higher than the reference's (its title's text from y 358 against 363); and once, after a refresh added unversioned files, the changes tree scrolled by 6 px |
| Log | Git log with graph and commit details | Partial | The commits', branches tree's and changes browser's right-click menus list IntelliJ's entries: the branches tree's runs the branch actions the branches popup runs, while Checkout Revision and the changes browser's actions are marked. The text filter works as IntelliJ's with its defaults: it applies on Enter, on leaving the field or by its clear icon, not while typing (`vcs.log.filter.text.on.the.fly` is off); it searches whole messages, case ignored unless matched, as a regular expression when that option is on and the text is one; text made of hashes (7 to 64 hex digits) shows the commits they start and those whose message mentions them first; the matches are highlighted in the subjects; and a filtered graph joins the shown commits through hidden ones. Checked against the reference: the same commits, highlights and backgrounds. Refresh, Cherry-pick and Show Diff in the commit's changes work. The table selects as IntelliJ's: Cmd (Ctrl) click toggles a row, Shift click and a drag extend from the anchor (`JTable.changeSelection`), a right press selects its row unless several are selected (`JBTable`), and Ctrl click on macOS shows the menu without selecting; Up, Down, Page Up, Page Down, Home, End and the keymap's caret moves (Cmd+Left and Right, Ctrl+A, E, N, P) move the selection as `ScrollingUtil` moves it, with the view scrolled as `JBViewport.scrollRectToVisible` scrolls it; Left and Right go to the child and parent commit (the keymap's `Vcs.Log.GoToChild` and `GoToParent`); Shift with the arrows and page keys, Ctrl+Shift+Home and End extend the selection, and Cmd+A selects every row (`BasicTableUI`); Cmd+C copies the rows (`VcsLogGraphTable.performCopy`). Runs of selected rows round only their outer corners (`VcsLogNewUiCellWrapper`), and each subject starts after its own row's graph (`GraphCommitCellUtil.getGraphWidth`, with the graph's recommended width). Several selected commits show a details panel each with a line between them, up to 50 and the overflow label (`CommitDetailsListPanel`), and their changes merged (`VcsLogUtil.collectChanges`, `zipChanges`); Copy Revision Number copies their hashes, Cherry-Pick and Revert Commits apply them one by one, and the menu hides and disables what IntelliJ's does for several commits. Checked against the reference build, selection, anchor, lead and scroll position after each click and key, and pixel for pixel: the selection runs, the stacked details, the overflow label, the menus' entries and the copied text. Not ported: dragging past the table's ends doesn't scroll it (`Autoscroller`), Go to Parent and Child on a merge or a fork don't offer their choice popup, Cmd+F (the table's speed search) and Cmd+D (its diff) do nothing, and the branch operations group offers only Rebase onto the commit (not the Branches and Tags submenus); a double click on a change, or on a folder of several, shows their diff as the Diff button does (`ChangesBrowserBase.onDoubleClick`, `getListSelectionOrAll`). The table's columns move and resize by dragging over the rows, as IntelliJ's hidden header lets them (`InvisibleResizableHeader`): a column follows the pointer and trades places past half its neighbor, an edge resizes the column it ends with the later columns giving the room, and a double click on a column's edge toward the commit column measures it again; checked pixel for pixel against the reference resized, moved and mid-drag. The order and widths last for the session: IntelliJ saves them with the project. Selecting the commits already shown reloads nothing; commits' details and changes, once loaded, show at once when selected again, and the details keep their scroll position, as IntelliJ's scroll pane does. The context menu has Copy Revision Number, Cherry-Pick, Revert Commit and Go to Parent or Child Commit; the rest are disabled (Create Patch, Show Repository at Revision, Compare Versions, Compare with Local, Checkout, Reset Current Branch to Here, Undo Commit, Edit Commit Message, Fixup, Squash, Drop, Interactive Rebase, Push up to Here, New Branch, New Tag). Go to Ref and graph options do nothing. The branch, user, date and path filters are labels. Selecting a branch does nothing, as in IntelliJ by default. The branches panel's search field filters the tree as IntelliJ's does (`BranchesFilteringSpeedSearch`): matches highlighted, the best one selected, the field red when nothing matches. Its toolbar follows the tree's selection as `BranchesDashboardActions` do: New Branch (from HEAD or the selected branch), Delete (refs none of which is current), Toggle Favorite, Navigate Log to Branch (the ref's commit, selected and centered) and Expand and Collapse All work; Compare with Current enables for a branch that isn't current but its comparison isn't ported, and Hide Branches, Show My Branches and the settings group are marked. Favorites are the branches popup's, and the tree orders the current branch, favorites, folders holding favorites, other folders, then other refs (`BranchTreeNodeComparator`). Checked pixel for pixel against the reference with a branch selected, after toggling a favorite and after navigating. Open difference: the reference draws the branch node icon (`AllIcons.Vcs.BranchNode`, `expui/general/vcs.svg`) from its light artwork recolored, where Jolt draws the dark file, whose line sits half a pixel higher; loaded by path, IntelliJ draws the dark file too, so the rule its icon classes follow (perhaps `platform/icons-impl`'s `toLoadParameters`, which loads the light artwork unless the icon's modifiers are dark) is still to be found. The details panel shows "Commit details" until a selection change leaves nothing selected, then "No commits selected" (`onEmptySelection`). Capped at 1000 commits. In the commits' changes several files can be selected (Cmd and Shift click, the selections of adjacent rows joined as `DefaultTreeUI` joins them), and Diff shows the selected ones (`getListSelectionOrAll`). The changes' presentation settings (the eye) open IntelliJ's popup in a window of its own: Group By Directory and Module (also Ctrl+P and Ctrl+M in the tree), which rebuild the tree keeping the selected changes (`KEEP_SELECTED_OBJECTS`), flat files showing their folder, and Show Details, which hides the commit details; checked pixel for pixel against the reference in each grouping and with the details hidden. The grouping and the details' visibility last for the session (IntelliJ saves them). Show Diff Preview is marked. Revert Selected Changes needs the target changelist dialog (`ChangeListChooser`) and the patch applier, and Show History for Revision the File History view, none of which Jolt has yet: both are marked, enabled as IntelliJ enables them. The tree's keyboard doesn't extend its selection (Shift with the arrows). A double click, Enter or Diff opens the changes' diff preview, which follows the selected commits and changes (see Diff). Searches were compared with the reference: plain text, other case, leading spaces, a short hash, a full one and two, regular expression characters with the option off and on, match case, a letter most commits have, a commit kept selected and one filtered out, and no match. The rows, their highlights, the graph, the columns, the scroll position, the details and the tab's name match. An empty repository's log shows "No changes committed." with Commit Local Changes and its shortcut below it, which opens the commit tool window, and "Loading commits…" while the log loads; its branches show the current branch before its first commit, as `BranchesDashboardUtil.getLocalBranches` adds it; checked pixel for pixel against the reference. With no match the table shows "No commits matching filters" and Reset Filters below it (`VcsLogMainGraphTable.updateEmptyText`, `StatusText`'s secondary line); the reference's link didn't react to its port's clicks, so Reset Filters is checked against the code only. The log's tab is named after the filters ("Log: 'text'", or the short hashes, `VcsLogTabsUtil.generateDisplayName`). A filtered graph keeps the whole graph's layout and colors and joins shown commits through hidden ones with dotted edges (`FilteredController`, `DottedFilterEdgesGenerator`), dashed as `getDashedStroke` dashes them, beside a shown edge that joins the same commits (in the order the reference showed: see fork-candidates). The edges are stroked as Java2D strokes them, each point moved to its pixel's center (Marlin's `NearestPixelCenter`) and with round caps; checked pixel for pixel against the reference, filtered and not, slanted edges included. Changed filters measure the Author and Date columns again (`myInitializedColumns`) and keep the first selected or top commit where it was in the view (`SelectionSnapshot`). The field shows its focus ring, and a hovered selected option `SearchOption.selectedHoveredBackground`. The Branch, User and Date filters work as IntelliJ's (`FilterComponent` and its popups): each shows its name, then its value and a cross once set ("Branch: feature", values over 20 characters shortened, several joined by |), clears from the cross (with its Clear tooltip), a middle click or the keymap's Delete in its popup, and opens its popup under itself lined up with its text (`calcHorizontalAlignment`), the clear shortcut advertised at the bottom. Branch offers Recent (a submenu), Favorites when there are several, the favorite branches with their stars, then Local and each remote as submenus; a click on a branch's star toggles it as a favorite without closing the popup; a branch value can be a name, a regular expression, an exclusion (-name), a full hash or a range (a..b), and the log shows the commits the matching branches reach (`getMatchingHeads`). User offers me (the current user, `resolveCurrentUser`) and the recent values, matching authors as `VcsLogUserFilterImpl` does; the current user's commits aren't bold while filtered by me alone (`isFilteredByCurrentUser`). A filter's name and value brighten while the mouse is over any part of it (`indicateHovering`). The text filter's field shows IntelliJ's help tooltip, "Filter by Commit Message or Hashes" and Vcs.Log.FocusTextFilter's shortcut (`createTooltipText`); both checked pixel for pixel against the reference. Date offers Last 24 hours and Last 7 days, by commit time. Paths offers Select… (the text popup, a path a line, relative to the root, a folder ending with a slash), Select in Tree… and the recent paths, the current ones checked; it reads "src/" or "src/ + 1" (the first path, over 30 characters shortened in the middle with three dots), and the log shows the commits Git finds touching the paths (`git log --full-history --simplify-merges -- paths` over every ref), keeping the shown commits until it answers. The tab is named after all the filters ("Log: made since 14/12/2026 by me", `getPresentation`), Reset Filters clears them all, and a wider filter moves the others behind the toolbar's expand icon, the text field shrinking to its least width (150, `TextFilterField.getMinimumSize`). Checked pixel for pixel against the reference: each popup and its steps (Local, Recent), their positions, a star toggled, the filtered tables, the filter row with values and hovered, the cross's tooltip, clearing and the tab names. Recent values last for the session (IntelliJ saves them, and the filters, with the project). Typing in the Branch and User popups filters them (`FlatSpeedSearchPopup`): the pattern shows in a field at the top, the popup keeps its size, Branch lists its submenus' branches under their names and User lists every user (capitalized, sorted), the item that is or starts with the pattern selected; Backspace edits the pattern (plain typing keys never run the keymap's Delete there, `IdeKeyEventDispatcher`) and Escape clears it before closing; checked pixel for pixel against the reference. Select… in the Branch and User popups shows IntelliJ's text popup (`MultilinePopupBuilder`) under the filter: an editor in the UI font with soft wraps holding the current values, one a line; Cmd+Enter (Ctrl+Enter) sets the filter to the values typed, separated by | or new lines ("me" for the current user), or clears it when there are none, and Escape or a click outside cancels; checked pixel for pixel against the reference, empty and typed in, apart from its ad, whose text IntelliJ lays out a few pixels narrower (it holds ⏎, perhaps drawn from a fallback font). Not ported: the search history (see Text fields); the text popup's completion of the values as they are typed (`TextFieldWithCompletion`); the Date's Select… (its period dialog, with microba's `DatePicker`); the Paths filter's Select in Tree… (`VcsStructureChooser`'s dialog); tabbing to a filter (its focus ring, Enter and Down showing its popup, Delete clearing it); the toolbar's overflow shows in the frame, where IntelliJ shows it in a window of its own over the toolbar |
| Branches | Branches popup and branch actions | Partial | Most actions work. Compare With, Show Diff with Working Tree, New Worktree, deleting and pushing tags are disabled. No smart checkout when local changes block it |
| Push, pull and update | Syncing with remotes | Partial | Push works, and its Diff opens a diff window, but Edit Source and Group By do nothing, and the target can't be edited. Automatic fetch is saved but never runs. Update always stashes and shows no updated files |
| Merge and rebase | Merge and rebase dialogs and processes | Partial | No conflicts dialog or merge tool: conflicts stay unresolved. No interactive rebase editor |
| Stash | Stashing and unstashing changes | Partial | Stash and the Unstash dialog work: apply, pop, reinstate the index, unstash as a branch, drop and clear. View opens the stash's changes in a diff window rather than IntelliJ's Paths Affected dialog. Unstash conflicts stay unresolved, as the merge tool isn't ported. No Stash tab in the Commit window |
| Reset, tags and remotes | Other Git operations | Ported | The dialogs are complete; deleting and pushing tags is under Branches |
| Cherry-pick | Applying commits from another branch | Partial | One commit from the log's toolbar or menu, with the cherry-picked-from suffix for published commits as the setting says. Conflicts stay unresolved (no merge tool); several commits at once aren't supported |
| Git settings | The Git settings page | Partial | The Git executable path is applied. Saved but not applied: the CRLF, detached HEAD, large file and file name warnings, cherry-pick suffix, push dialog options, protected branch rules, remote check, credential helper and stash options |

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
| `editorconfig` | Applies `.editorconfig` properties (indentation, charset, line endings, final newline, trailing whitespace) to the editor, and helps edit `.editorconfig` files | Todo | Applying the properties matters most; editing help could come from LSP or TextMate |
| `env-files-support` | `.env` files: highlighting, plus completion and usages of variable names in Java, Kotlin, Python and PHP code | Todo | MIT, not Apache 2.0: bundled from adelf/idea-php-dotenv-plugin. Highlighting could come from LSP or TextMate; completion in code needs a language server |
| `copyright` | Inserts and updates copyright notices | Todo | |
| `grazie` | Spelling and grammar checks | Todo | Uses LanguageTool, which is LGPL 2.1: check before porting |
| `emojipicker` | Emoji picker for text input | Todo | |
| `commander` | Two-panel project view | Todo | |
| `macros` | Recording and replaying editor actions | Todo | |

### Code insight

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `lsp.ui` | Settings page for configuring language servers | Todo | Jolt's LSP support needs a page like it |
| `peek-definition` | Shows a definition in a popup | Todo | Through LSP |
| `IntelliLang` | Language injection, such as SQL inside strings | Unsupported | Needs PSI; some language servers handle embedded languages |
| `completion-ml-ranking`, `turboComplete` | Machine-learned completion ranking and speedups | Unsupported | Work on IntelliJ's own completion; language servers rank theirs |
| `search-everywhere-ml`, `findUsagesMl`, `ml-local-models` | Machine-learned ranking for search and usages | Unsupported | Models trained on IntelliJ's usage statistics |
| `search-everywhere-lucene` | Lucene-indexed Search Everywhere tabs | Unsupported | Experimental upstream; Jolt searches files directly and gets symbols from LSP |
| `xray` | X-Ray mode for inlay hints | Todo | With inlay hints |
| `textmate` | TextMate grammar highlighting | Todo | Possible fallback where no language server exists |
| `jsonpath`, `xpath` | Evaluating JSONPath and XPath expressions | Todo | |
| `webp` | WebP images | Todo | With an image viewer |
| `java`, `kotlin`, `groovy`, `properties`, `sh`, `restructuredtext`, `htmltools`, `lombok`, `javaFX`, `compose`, `java-i18n` | Language and framework support | Replaced | Language servers through LSP |

### Markdown

| Plugin | What it is | Status | Notes |
|---|---|---|---|
| `markdown` | Highlighting, folding, structure, and navigation and checks for links | Replaced | A Markdown language server (such as Marksman) and the TextMate grammar |
| `markdown` | Preview beside the editor, kept in sync while typing | Todo | Upstream renders it in JCEF (Chromium); Jolt needs a native renderer or a web view |
| `markdown` | Formatting actions, list and header typing help | Todo | |
| `markdown` | Table editing: formatting, row and column actions | Todo | |
| `markdown` | Table of contents generation | Todo | |
| `markdown` | Code fences highlighted in their own language | Todo | |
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
| XML (top-level `xml/`) | XML and DTD editing | Replaced | An XML language server |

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
