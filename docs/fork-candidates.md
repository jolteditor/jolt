# Fork candidates

Jolt replicates IntelliJ pixel for pixel for now, quirks included. Once enough is replicated, Jolt will
part from IntelliJ and start changing and improving things. This list collects what to revisit then:
behaviour Jolt reproduces only for compatibility, because IntelliJ has a bug, a workaround, an
inconsistency or a weaker design there.

Each entry says what IntelliJ does, where it comes from, where Jolt reproduces it, and what a fork
could do instead. Add to it whenever a port reimplements something like that, so it does not have to
be rediscovered.

## Text rendering

### Integer and fractional text metrics mixed

- **IntelliJ:** most UI text is laid out and drawn with integer font metrics (`FRACTIONALMETRICS_OFF`):
  each glyph advances by its advance rounded to whole pixels, so text is a little wider and unevenly
  spaced. Painters that call `UISettings.setupAntialiasing(g)` switch to fractional metrics on macOS
  (`getPreferredFractionalMetricsValue`) but stay integer on Windows and Linux. Among them are the
  empty editor text (`EditorEmptyTextPainter`) and `ActionButtonWithText`. `SimpleColoredComponent`
  calls it too, then resets the hint at once. On a Retina default screen the UI's labels are fractional, and components that
  draw their text themselves (`Breadcrumbs`) draw it integer, but measure it fractional: "Version Control" is drawn 98 pixels
  wide in a crumb made for 99, "Color Scheme" 89 in one for 88.
- **Jolt:** `jolt_ui::integer_metrics` wraps gpui's platform text system and moves UI glyphs onto
  rounded advances. `fonts::painter_font` and `text_metrics::painter_string_width` follow the macOS
  rule for those painters, `fonts::integer_ui_font` and `text_metrics::integer_string_width` are for those that stay integer.
- **Fork:** use one layout everywhere, fractional (as gpui does natively), and drop the text-system
  wrapper and the painter font.

### Widths added up character by character

- **IntelliJ:** the editor adds the widths of a text's characters up as single precision numbers, one by one and per fragment. A
  place that should be a whole number comes out just below it, and is cut off to the point before: the last side of a match that
  goes on in the next wrapped row, or a list's place at some columns. A tab's columns are rounded up from such a sum
  (`EditorUtil.columnsNumber`), so that one can count too many, which is one more step for Right with the caret inside tabs.
- **Jolt only:** its places are exact, so that these are a point or a step apart.

### Lines wrap too early at characters that may show a name

- **IntelliJ:** a character that has a name for when it can't be seen, such as a joiner, counts as wide as its name where lines are
  wrapped, also between letters or emoji, where it is shown as it is and takes no room (`TextFonts.measure`).
- **Jolt:** the same (`CharWidths::width` in `crates/jolt-editor/src/char_widths.rs`).
- **Fork:** ask `shown_as` with the characters beside it.

### UI text without kerning

- **IntelliJ:** Java2D lays UI text out from the glyphs' advances alone, so with no kerning, since
  IntelliJ's UI fonts don't ask for it ("Current File" is 71.6 pixels at 13 instead of the kerned
  71.4).
- **Jolt:** the text-system wrapper rebuilds UI lines from the advances. CoreText kerns a line even
  when its features turn `kern` off, so it can't be left to the font features.
- **Fork:** kern UI text, as native toolkits do.

### Bold UI text on Windows is the regular font made thicker

- **IntelliJ:** on Windows its bold Inter has the regular font's widths: the trust question's title is 189 pixels wide, the sum of
  Inter Regular's rounded advances at 14, where Inter SemiBold's come to 197. So Java seems to thicken the regular font there,
  rather than take the semi-bold one as on macOS.
- **Jolt only:** the semi-bold font on every system, so bold texts are a little wider than IntelliJ's on Windows.

### Fonts told apart by the order of their features

- **Jolt only:** the text system cannot be told per call whether to round advances. So the
  fractional UI font carries the same OpenType features as the integer one, listed in another order
  (`fonts::fractional_ui_font_features`), and the wrapper keys on the features.
- **Fork:** goes away with the entry above.

#### The containing branches' head is measured with two spaces

- **IntelliJ:** VcsLogBundle `vcs.log.details.in.branches` is
  `In {0,choice,1#{0} branch|2# {0} branches}:`, so for several branches the head reads
  "In  3 branches: " with two spaces. `CommitPresentationUtil.getBranchesLinkText` measures that
  string to decide how many branch names fit, and the HTML panel then collapses the spaces, so
  the line gives up a space's width it never shows and cuts names earlier than it needs to.
- **Jolt** measures the head with both spaces and shows one (`commit_details::branches_text`).
- **Fork** could drop the space from the plural choice, or measure what the panel shows.

### One character beyond Latin-1 changes where every line breaks

- **IntelliJ:** Swing's HTML text (`GlyphView`) breaks lines after white space alone, unless the document has a character beyond
  Latin-1 anywhere: then it uses `BreakIterator`, which also breaks after hyphens and before brackets. So a message ending in
  "…" wraps "well-known" at its hyphen, and the same message ending in "?" doesn't.
- **Jolt** does the same in `jolt_ui::wrapped_text` (`breaks_between`, `is_wide`).
- **Fork** could break at hyphens everywhere.

### Whole words fit by a rounded width, parts of words by the exact one

- **IntelliJ:** Swing decides whether a word still fits by its width rounded to whole pixels, but where to cut a word that is
  longer than a line by the exact width, so the two can differ by a pixel.
- **Jolt** does the same in `jolt_ui::wrapped_text`.
- **Fork** could use the exact width for both.

## Layout and painting measure text differently

- **IntelliJ:** `ActionButtonWithText` lays its text out with the component's integer metrics, but
  paints it after `setupAntialiasing`, with fractional ones. On macOS the text is narrower than the
  room it was given. `RedesignedRunConfigurationSelectorButton` overrides the layout to measure with
  `GraphicsUtil.fontMetrics`, which is always fractional, but its minimum size
  (`computeTextComponentMinimumSize`) still uses the integer metrics.
- **Jolt:** the main toolbar's run configuration selector reproduces these widths (`main_toolbar.rs`).
- The same split affects popup menus. `BegMenuItemUI.getPreferredSize` takes integer widths,
  then `BegMenuItemUI.paint` and `IdeaMenuUI.paint` use `UISettings.setupAntialiasing`.
  Jolt's `PopupMenu::render_level` keeps the integer panel width but draws the labels and
  positions the shortcuts with the painter's metrics.
- **Fork:** measure and paint with the same metrics.

### Odd pixels of centred text go above

- **IntelliJ:** Swing's `layoutCompoundLabel` halves the view height and the text height separately,
  as integers. When their difference is odd, the spare pixel goes above the text. So labels and button
  text sit a pixel lower than true centring would put them.
- **Jolt:** `FontMetrics::label_baseline`, used by `Button` and the dialogs.
- **Fork:** centre text exactly.

### Strokes snap to pixels, fills don't

- **IntelliJ:** with antialiasing and the default stroke control, Java2D moves a stroke's points to
  the centres of their pixels (Marlin's `NearestPixelCenter`), but `AAShapePipe` never does this
  for fills. A filled and outlined shape can have its fill half a pixel off its outline, and the
  log's tag dot sits off the grid its outline snaps to.
- **Jolt:** `jolt_ui::java2d::paint_path` normalises strokes only. Shapes and icons are
  supersampled and averaged down to match Marlin's area coverage, because tiny-skia draws strokes
  1px wide or thinner as hairlines.
- **Also:** the Git log's graph strokes through gpui's path rasteriser, whose round caps cover their
  last pixel row more than Marlin's (fully where Marlin covers 85%), so the pixel where two rows'
  halves of an edge meet, and the ends of dashes, are a shade off.
- **Also:** small filled curves differ too: Marlin's coverage of a search match's rounded corners
  changes with the box's subpixel position (one box's top corners come out nearly square, another's
  round), where Jolt's supersampled fill is the same at every position.
- **Fork:** paint shapes with one rasteriser and no normalisation emulation, and snap fills and
  strokes the same way where crispness matters.

## DPI and scaling

Jolt draws at each window's scale, but to match IntelliJ it reproduces how Java2D and Swing behave
at 1x and on a Retina (2x) screen, which differ in several ways. A fork could make rendering one
DPI-independent design: lay out in exact units, snap to device pixels in one place, and look as
crisp at 1x, 2x and fractional scales (Windows 125% and 150%, Linux) as the screen allows.

### Text metrics chosen once, from the main screen

- **IntelliJ:** `AppUIUtil.adjustFractionalMetrics` gives the UI integer metrics when the default
  screen is at 1x on macOS and fractional ones otherwise, decided as the look and feel is set up.
  A window on another screen keeps the main screen's metrics, and moving the main screen's scale
  changes nothing until the theme changes. The same text is wider at 1x than at 2x.
- **Jolt:** `fonts::detect_ui_fractional_metrics` at start, used by `integer_metrics` and
  `text_metrics::java_string_width`; not decided again on a theme change.
- **Fork:** lay text out with exact advances at every scale, so a window's layout doesn't depend on
  which screen is the main one, and only rasterize per window.

### Labels and colored text round their widths differently

- **IntelliJ:** with fractional metrics a `JLabel` is `FontMetrics.stringWidth` wide (the advances'
  sum rounded), while `SimpleColoredComponent` sums `TextLayout` widths as floats and rounds the total
  up (`computeTextWidth`). The same text in a label and in a tree cell can differ by a pixel, which
  moves the Settings tree's width and the combos' widths on a Retina screen.
- **Jolt:** `text_metrics::java_string_width` and `java_text_width`, used where each Swing class
  measures.
- **Fork:** one text measure for every component.

### Stroke normalization depends on antialiasing and the scale

- **IntelliJ:** antialiased strokes move to device pixel centers at every scale, unless the painter asks for
  `VALUE_STROKE_PURE`. At 2x a stroke a logical pixel wide then covers one device pixel and half of each beside it, so
  balloon outlines, color swatches and breadcrumb separators are soft. Strokes without antialiasing do so at 1x only, and
  are crisp at both.
- **Jolt:** `java2d::StrokeControl` (`Pure`, `Unsmoothed`, `Normalize`) and `java2d::normalizes`.
- **Fork:** snap every stroke so that its edges fall on device pixels (by its width in device
  pixels), at every scale.

### Sizes aligned to odd device pixels

- **IntelliJ:** the log graph's sizes go through `PaintUtil.alignToInt` with `ODD` (line width,
  circle diameter), so a 1.5 pixel line is 1 device pixel at 1x and 3 at 2x, and node circles are
  odd-sized and placed off center by half a pixel (`selectedCircleRadius`). Many borders are a
  logical pixel, which is 2 device pixels at 2x.
- **Jolt:** `commit_table::graph_painter::GraphMetrics` and the Darcula borders keep these sizes.
- **Fork:** pick sizes per scale for a consistent look (hairlines of one device pixel, circles
  centered on their line).

### Glyphs drawn differently at 1x and 2x

- **IntelliJ:** on a Retina screen Java2D draws glyphs on whole device pixels (no subpixel
  positioning unless the runtime is given a subpixel resolution) and without the font smoothing
  (stem dilation) it applies at 1x, so text is thinner at 2x. CoreText renders the editor's glyphs
  with crisp, pixel-aligned stems there.
- **Jolt:** `integer_metrics::smoothing` turns dilation off and forces gpui's subpixel variant to 0
  above 1x. Glyphs still land up to about a device pixel from where Java2D puts them (most visible
  as dark text on a light theme, where the reference's stems are always whole pixels and Jolt's
  straddle two), and differ slightly in their edge pixels. Rounding each advance to a device pixel makes it worse.
- **Decided:** this difference is accepted, and glyph edges need not match IntelliJ's. No gpui fork
  is needed to change them: `IntegerMetricsTextSystem` could rasterize the glyphs itself
  (`rasterize_glyph`, `glyph_raster_bounds`). Do that only to make text look better.
- **Fork:** take control of glyph rasterization (gpui's text system), keep subpixel positioning for
  even spacing, and offer the smoothing as a setting rather than a side effect of the scale.

### Raster icons scaled up by repeating pixels

- **IntelliJ:** a few bundled icons are 16 pixel PNGs (microba's date picker and calendar buttons),
  which Java2D scales up nearest-neighbor at 2x: blocky on a Retina screen.
- **Jolt:** `date_picker::raster_image` does the same.
- **Fork:** draw them as SVG icons (or ship 2x artwork).

### SVG icons antialiased differently at 2x

- **IntelliJ:** JSVG rasterizes the check box icons (`checkBoxSelected.svg` and its disabled
  variant) with thin, crisp edges at 2x.
- **Jolt:** gpui's SVG rasterizer spreads the check mark's edges over a pixel more, a difference of
  up to about 80 levels on its edge pixels (seen in the Select Paths to Filter by dialog).
- **Fork:** pick one rasterizer for icons and tune it for the screen's scale, rather than matching
  JSVG's output.

### Fractional scales untested

- **IntelliJ:** at fractional scales (125%, 150%, 175% on Windows and Linux) it rounds many sizes
  through `JBUIScale` and `PaintUtil`, leaving layouts and lines on half pixels.
- **Jolt:** follows the same code where ported, but has only been compared with the reference at 1x
  and 2x.
- **Fork:** verify and design for fractional scales: snap layout edges to device pixels, keep
  1-device-pixel hairlines, and scale icons from vectors.

## Git log

### The paths chooser paints part of its selection as a list

- **IntelliJ:** `VcsStructureChooser`'s renderer puts a `VirtualFileListCellRenderer` (a list's
  renderer, on a fictive `JBList`) beside the check box. It paints the list's colors over the tree's
  rounded selection: the focused selection only for the row the tree says has the focus (the lead),
  so in a focused tree every other selected row shows the unfocused gray beside a blue check box
  column, and the renderer, stretched to the tree's width, squares the selection off at its right
  end.
- **Jolt:** `structure_chooser::StructureChooser::cell`, with `CellState::lead` added to the tree.
- **Fork:** render the name as a tree cell (`ColoredTreeCellRenderer`) and let the tree paint the
  selection.

### A Space typed in the paths chooser's speed search also toggles a check box

- **IntelliJ:** `VcsStructureChooser` toggles the selected rows' check boxes on Space's key press,
  and the tree's speed search adds typed characters on the key typed event, so with the search
  popup open a Space goes into the pattern and toggles the check boxes too.
- **Jolt:** the tree's speed search doesn't stop the key from going on (`Tree::search_key`), so the
  chooser's Space handler still runs.
- **Fork:** let the speed search consume the keys it types, or toggle only while no search shows.

### The push dialog's files are only those of the commits listed

- **IntelliJ:** with the repository's row selected, the files are those of the commits under it: the newest 20, twice as many
  after each "...". Nothing says that a push of more commits changes other files too (`PushLog.collectSelectedCommitNodes`).
- **Jolt:** the same (`push_dialog.rs`, `selection_changed`).
- **Fork:** show the files of all the commits that get pushed.

### The push dialog suggests the same name once per remote

- **IntelliJ:** the target's field suggests the branches of all remotes, though the text only names a branch of the chosen remote. A
  name that two remotes have is in the list twice, without telling which remote is meant; both do the same.
  `GitPushTargetCompletionProvider.getRemoteBranchNames`.
- **Jolt:** the same, in `push_targets.rs`.
- **Fork:** the chosen remote's branches first, then the other names once, with the remotes that have them at the right.

### The push dialog's suggestions have an empty tip

- **IntelliJ:** the line under a list of suggestions shows one of several tips. A field whose list has no tip of its own gives an empty
  text instead of none (`TextCompletionProviderBase.getAdvertisement`), so that every third time only "Next Tip" is there.
- **Jolt:** the same, `ValuesKind::Several`'s `tip` in `push_dialog.rs`.
- **Fork:** leave the empty one out.

### The push dialog glues the lines of a fetch's error together

- **IntelliJ:** the row that tells why a fetch failed (`PushController.createFetchErrorNode`) has git's message with its line breaks, for
  which Swing draws nothing: "Could not read from remote repository.Please make sure you have the correct access rightsand the
  repository exists."
- **Jolt:** `PushDialog::row_cell` leaves the line breaks out.
- **Fork:** a space for each, or the first line only and the rest in a tooltip.

### Git's count of objects is read as a number of 5000

- **IntelliJ:** the progress of a fetch or push reads "Counting objects: 50%" as 50 objects of an assumed 5000, from the time when git
  gave no percentage, so that the first twentieth of the bar hardly moves (`GitStandardProgressAnalyzer.Operation`).
- **Jolt:** the same (`transferred` in `jolt-git/src/progress.rs`).
- **Fork:** take the percentage.

### The push dialog's speed search marks no matches, and matches its "..." row by a class name

- **IntelliJ:** `PushLog`'s renderer (`CheckboxTreeCellRenderer`) runs its text renderer's
  speed search highlighting before the node appends its text, so no match is ever marked. Its
  search text is a node's `toString`, and the "..." row that loads more commits
  (`TextWithLinkNode`) has none of its own, so it matches by its component's Java object string
  (`com.intellij.dvcs.push.ui.VcsLinkedTextComponent@…`): typing "com" or "vcs" selects it.
- **Jolt:** `PushDialog`'s tree matches "..." by that class name and its renderer marks nothing.
- **Fork:** highlight after the node renders, and search "..." by its text or not at all.

### A double click on the paths chooser's check box toggles it once

- **IntelliJ:** the chooser toggles a check box in a `ClickListener` on the tree, but
  `FileSystemTreeImpl` installed a `DoubleClickListener` first, which consumes the second click of a
  double click (for `performEnterAction`, which does nothing there but fire OK actions the chooser
  never adds). So the first click toggles, the second doesn't, and a third does again; on a folder
  the double click also opens or closes it.
- **Jolt:** `structure_chooser::StructureChooser::cell` skips a release with a click count of 2.
- **Fork:** ignore check box clicks for expansion and toggle on each click, or on single clicks
  only.

### The labels' tooltip flickers as the mouse moves

- **IntelliJ:** `IdeTooltipManager.eventDispatched` treats a mouse move over the log's table, which
  has no tooltip text (`isTooltipDefined`), as leaving it: once the labels' balloon has faded in,
  any move hides it, even a pixel over the labels, and `GraphCommitCellController` asks for it again,
  so it comes back 500 ms later where the mouse stopped. The labels' area is measured in the cell's
  data after the New UI's gap (`getPointInCell`), so it starts 8 pixels before the labels. A balloon
  moved by `doShow` keeps the content it was made with.
- **Jolt:** `jolt_ui::ide_tooltip::IdeTooltips::owner_mouse_moved` and `LogView::on_labels`.
- **Fork:** keep the tooltip while the mouse stays over the labels, test the labels where they are
  painted, and update a moved balloon's content.

### The compact view has several labels when all branches are tracked

- **IntelliJ:** Compact References View shows one label for all of a commit's references. When there are only the current branch and
  local branches with the remote ones they track, `SimpleRefGroup.buildGroups` has nothing left to group and returns before it
  merges them, so each pair keeps its label. One more branch or tag on the commit makes a single label of them all.
- **Jolt:** `LogRefs::with_rest`.
- **Fork:** one label, always.

### Highlighting of not cherry-picked commits stops without a word when it fails

- **IntelliJ:** the highlighter (`CherryPickedCommitsHighlighter`) counts as on while it has a branch to compare with, whether the
  comparison ended well or not. After an error the option stays checked and nothing is gray. When another branch was checked out, a
  refresh switches it off, without the balloon that tells of a changed filter.
- **Jolt:** `GitLogView::{compared, update_comparison}`.
- **Fork:** switch the option off after an error, and tell why it went off in both cases.

### The date picker's "none" fails the dialog

- **IntelliJ:** microba's calendar has a "none" button that empties the date picker, and
  `DateFilterComponent.getAfter` (and `getBefore`) then calls `getTime()` on the null date, so OK
  in the Date filter's Select Period dialog throws with a box checked and its date set to none.
- **Jolt:** `jolt_ui::calendar_pane` keeps the none button; `date_filter_dialog::DateFilterContent::dates`
  treats an empty picker as unchecked, which leaves the filter as it was, as the exception does.
- **Fork:** hide the none button there (`setShowNoneButton(false)`), or validate the dialog
  (`validateInput` exists but `DialogBuilder` never calls it).

### Column widths measured before the highlighters run

- **IntelliJ:** `VcsLogGraphTable.getColumnWidthFromData` sizes the author and date columns once, as
  the first rows arrive. That is before `VcsLogCommitsHighlighter.update` turns on bold for the
  current user's commits, so the bold name is measured in the regular weight, and a long bold name
  can be cut. The widths are then frozen (`myInitializedColumns`) until the columns are reset.
- **Jolt:** `GitLogView::column_widths` measures in the plain style.
- **Fork:** measure in each row's actual style, and refresh when the highlighters change.

### A moved log column keeps the width of its old place

- **IntelliJ:** the New UI gives the log table's first and last columns an 8 pixel gap on their
  outer side (`VcsLogNewUiCellWrapper`) and adds it to the width it measures for them
  (`VcsLogNewUiTableCellRenderer.getAdjustedWidth`). A column is measured once
  (`VcsLogGraphTable.myInitializedColumns`), so one moved to or from an outer place keeps a width
  with or without the gap while its cell lays out for the new place: the date moved inside the
  table keeps 8 pixels too many, the author moved to the front loses 8 pixels of its text.
  The Hash and GPG Signature columns have fixed widths, which are worked out with every layout.
- **Jolt:** `CommitTable::view_widths` and `measured_columns`.
- **Fork:** measure a column again when it moves, or add the gap when laying out.

### The GPG Signature column's tooltip gets lost

- **IntelliJ:** `ExternalStatusCellRenderer` gives its cell a tooltip ("Verified GPG signature", "No GPG signature"), but the New UI
  wraps the cell in a `SelectablePanel` (`VcsLogNewUiCellWrapper`), which doesn't pass it on, so none ever shows. Only the details
  tell what the icon means.
- **Jolt:** the column has no tooltip (`commit_table/signature_column.rs`).
- **Fork:** show the details' tooltip there, with the key and who signed.

### The tags in a commit's details are filled with another background

- **IntelliJ:** The icons before a commit's branches and tags are filled with `Panel.background`, but the details around them have the
  tool window's or a dialog tree's background. In light themes the tags are slightly darker inside. (`ReferencesPanel.createIcon`)
- **Jolt:** The same in `crates/jolt-workbench/src/commit_details.rs` (`tag_fill`).
- **Fork:** Fill them with the details' own background.

### Commit details' reference borders come from the previous commit

- **IntelliJ:** `CommitDetailsPanel.setRefs` picks the branches panel's bottom border from the
  tags panel's visibility. When the panels get references equal to their last ones,
  `ReferencesPanel.setReferences` returns early and the panel keeps its old visibility, and a new
  panel starts visible. So until a commit with tags has been shown, the branches have no gap below
  them, and a commit can keep the border that an earlier one set.
- **Jolt:** `commit_details::RefsState`.
- **Fork:** set the borders from the references being shown.

### Hover colour's alpha mixes the wrong way round

- **IntelliJ:** `VcsLogGraphTable.getHoveredBackgroundColor` mixes the opaque hover colour into the
  row background by the hover colour's alpha, as the background's weight. So a nearly opaque white
  (`#FFFFFFED`) gives a row only 7% lighter.
- **Jolt:** `hovered_background` in `commit_table/cells.rs`.
- **Fork:** treat the colour's alpha as plain alpha compositing, and fix the theme values to suit.

### Regrouping a changes tree folds it

- **IntelliJ:** `ChangesTree.onGroupingChanged` rebuilds with `KEEP_SELECTED_OBJECTS`, which restores the selection alone. Only the
  folders above selected files are open afterwards, and with nothing selected the tree folds to its top.
- **Jolt:** `ChangesTree::regroup` in `changes_tree.rs`.
- **Fork:** keep the open folders that both groupings have, and open the rest as at first.

### A refreshed tree can select another file

- **IntelliJ:** `TreeState` looks for a node that is gone by its index among its parent's children, so when a selected file or
  folder disappears (or the grouping changes in the Commit window) the selection lands on whatever has its place now.
- **Jolt:** `jolt_ui::tree_state`.
- **Fork:** select the nearest sibling after a removal, and keep the selected files after regrouping.

### ⌃P never groups by directory

- **IntelliJ:** `ChangesView.GroupBy.Directory` has ⌃P in the macOS keymap, but a focused tree takes ⌃P for the row above.
  The popup shows the shortcut all the same.
- **Jolt:** `ACTIONS_BELOW_THE_TREE` in `changes_tree.rs`.
- **Fork:** give it a shortcut that works.

### The folder for the repository's root has no name

- **IntelliJ:** grouped by directory alone, the files are under a folder node with an empty text, only its count.
- **Jolt:** `stage_tree.rs`, `group`.
- **Fork:** leave the node out, or show the project's name.

### Cherry-Pick is offered for merge commits

- **IntelliJ:** the log's and a file history's Cherry-Pick is enabled for merge commits (`VcsCherryPickAction`), though git refuses them
  without being told which parent to take, so that all it does is show git's error. Revert Commit is disabled for them.
- **Jolt:** the same (`log_view.rs`, `file_history_view.rs`).
- **Fork:** disable it, or ask for the parent.

### Commit columns share too little room by their numbers

- **IntelliJ:** a commit table narrower than its columns cuts all of them alike (`JTable.doLayout`), so the graph and the dates
  get cut while authors have room to spare; the table never scrolls sideways.
- **Jolt:** `table_header::share_width`.
- **Fork:** give the subject what is left, and hide columns once there is no room for them.

### Titles of comparisons shorten in three ways

- **IntelliJ:** a title without room ends in dots after a letter fewer than fits (`JBLabel.setCopyable`), a path loses folders in its
  middle (`SplitBySeparatorPolicy`), and a revision is cut off (`ContentRevisionLabel`).
- **Jolt:** `CopyableLabel` in `jolt-ui`, and `diff_viewer.rs`.
- **Fork:** one way, with the whole text in the tooltip.

### Git can't apply every patch

- **IntelliJ:** it writes the lines of a patch with LF and in the patch's encoding, whatever the file has (`UnifiedDiffWriter`), so that
  `git apply` refuses the patch of a file with CRLF line separators or in another encoding. IntelliJ's own Apply Patch takes it. Such
  a file that is added comes out with LF.
- **Jolt:** the same (`patch.rs` in `jolt-diff`).
- **Fork:** keep each line's own separator and bytes, as `git diff` does.

### A patch's name without a folder goes anywhere

- **IntelliJ:** Create Patch takes the name as it is typed (`Paths.get(fileName)` in `CreatePatchCommitExecutor`). One without a folder goes
  into the folder that the program was started in, or fails there, and the dialog doesn't say where that is.
- **Jolt:** the same (`create_patch.rs`).
- **Fork:** put it into the folder that the dialog suggested.

### A merge makes an empty patch

- **IntelliJ:** Create Patch on a merge commit takes only the files that differ from all parents (`VcsFullCommitDetails.getChanges`). For
  an ordinary merge there are none, and it writes a file with nothing but the message, and says that it was successful.
- **Jolt:** the same (`create_patch_of_commits`).
- **Fork:** disable it for such a merge, or offer the changes against the first parent.

### Checkout Revision doesn't say which

- **IntelliJ:** the commit menu's Checkout names the entry for the commit itself "Revision 'hash'" beside the branches
  (`GitCheckoutActionGroup`), but shows "Checkout Revision", as the action's own update sets its text again.
- **Jolt:** the same (`commit_actions.rs`).
- **Fork:** name the commit.

### The notification about a deleted tag counts remotes the wrong way round

- **IntelliJ:** `GitDeleteTagOperation` picks the texts for one or for several remotes by the wrong number, and a failed Restore has the
  tag's name with its `<code>` tags in the title.
- **Jolt:** both right (`branch_actions.rs`).
- **Fork:** keep it.

### Two ways to stash, one of them unasked

- **IntelliJ:** what a checkout, a merge or a reset does with local changes in its way (stash or shelve) follows the option of Update
  Project (`GitVcsSettings.getSaveChangesPolicy`), which the question's text alone tells.
- **Jolt:** it always stashes, as it has no shelf (`smart_operation.rs`).
- **Fork:** keep it.

### A canceled reset counts as failed

- **IntelliJ:** Don't Reset in the question about local changes ends in the notification of a failed reset (`GitResetOperation`).
- **Jolt:** nothing more is said.
- **Fork:** keep it.

## Version control

### Backslashes at the end of an argument in the Git console

- **IntelliJ** (`ParametersListUtil.escape`): an argument in quotes that ends with backslashes is written with them after the closing
  quote: `"two "\\`. Pasted into a terminal, the command is another one.
- **Jolt:** the same (`escaped` in `crates/jolt-git/src/console.rs`).
- **Fork:** write the command as a shell would take it.

### Blanks between two colors are lost in the Git console

- **IntelliJ** (`VcsConsoleLine.create`): a part of a line that is only blanks is left out, also between two parts with different
  colors, which then stand together.
- **Jolt:** the same (`Lines::end_line` in `crates/jolt-git/src/console.rs`).
- **Fork:** leave out only lines that are blank as a whole.

### Choosing the display of changes that is already shown switches to the other

- **IntelliJ:** Configure Local Changes has "Staging Area" and "Changelists", of which one is checked. Choosing the checked one switches
  to the other, as each is a toggle of its own (`GitToggleStagingAreaAction.setSelected`). "Diff" and "Source" in the menu above it
  behave as options do.
- **Jolt:** the same (`choose_option` in `crates/jolt-workbench/src/workbench/changes.rs`).
- **Fork:** leave the checked one on.

### A comparison from the Repositories window has its path twice

- **IntelliJ:** Compare with Local there names the file's path on both sides, though it is the same file. The paths are compared as a
  remote and a local one, which never equal each other (`RemoteFilePath.equals`), so the title takes the file for a moved one.
- **Jolt:** the same (`ChangeRequest::is_of_browsed_file` in `crates/jolt-workbench/src/change_diff.rs`).
- **Fork:** name the path once.

### The line about a compared branch vanishes

- **IntelliJ:** "Show Diff with Working Tree" of a branch opens with a line that tells which side is which, and with the link
  "Swap branches". The line's text is set before its pane has a width, so it takes the height 0 and keeps it until the text is set
  again, which happens once git has answered. So neither the line nor the link shows while git works, and in small projects, where git
  answers before the window has been laid out, they never do (`CompareBranchesDiffPanel`).
- **Jolt:** always shows them, grayed while git works, as they are meant to be (`compared_changes.rs`).
- **Fork:** nothing to do.

### A file that a merge added looks deleted

- **IntelliJ:** a file in none of a merge's parents is compared as the merge on the left and nothing on the right, as if it had been
  deleted: where the left parent has no such file, the merge and the right parent are compared
  (`MergedChangeDiffRequestProvider.MyProducer`). The list shows it as added.
- **Jolt:** the same (`LogChange::compared` in `crates/jolt-workbench/src/log_changes.rs`).
- **Fork:** compare nothing with the merge.

### A merge's change says less than is known

- **IntelliJ:** a file that a merge changed in different ways for its parents (new for one, renamed for the other) shows as modified,
  without its old name (`VcsStatusMerger`).
- **Jolt:** the same (`LogChange::as_change`).
- **Fork:** say what it is for each parent in the row's tooltip, or list the parents' groups by default.

### "When files are deleted: Ask" doesn't ask

- **IntelliJ:** without the staging area, "Ask" takes deleted files out of the index as silently as "Delete silently" does
  (`GitVFSListener.processDeletedFiles`). Moved files are told to git unless both options are "Do not …"; with one of them the other
  half is done as well (`performMoveRename`).
- **Jolt:** the same (`choose` and `process` in `crates/jolt-workbench/src/workbench/vcs_listener.rs`).
- **Fork:** the list has only the choices that make a difference, and a move is told to git always.

### Cancel with "Don't ask again" means never

- **IntelliJ:** a question about new files that is cancelled with "Don't ask again" ticked switches adding off for good, also when it
  was closed with Escape (`VcsDoNotAskOption`, `AbstractSelectFilesDialog.MyDoNotAskOption`).
- **Jolt:** the same (`Workbench::ask_about`).
- **Fork:** the buttons say it ("Never Add"), and Escape changes nothing.

### Changes are looked for in the wrong direction

- **IntelliJ:** a patch's change that isn't at its own line is looked for near there. A part before it is then checked, but the place
  found counts forward from there instead of back; and where the text has become shorter than the change's line, nothing above is
  searched (`GenericPatchApplier`).
- **Jolt:** the same (`crates/jolt-diff/src/patch_applier.rs`).
- **Fork:** search both ways from the nearest line that exists.

### A patch with nothing left to do was "partially" applied

- **IntelliJ:** when all files of a patch are skipped, it says that some changes were. "All changes … are already contained" shows when
  as many were skipped as are left (`PatchApplier.nonWriteActionPreCheck` compares with the list it has just taken them out of).
- **Jolt:** the same (`Checked::status` in `crates/jolt-workbench/src/change_patches.rs`).
- **Fork:** compare with the number of all files.

### Folders stay when their last file goes

- **IntelliJ:** reverting changes that made or moved files leaves their empty folders (`PatchApplier`), though git doesn't know folders.
- **Jolt:** the same (`EditorArea::apply_patches`).
- **Fork:** remove the folders that a patch has emptied.

## Layout

### Choosing a tab of a tool window scrolls the others

- **IntelliJ:** `ContentManagerImpl` deselects the tab in front before it selects another, and the header is laid out in between
  (`TabContentLayout.layout`), where no selection counts as the first tab. So with more tabs than fit, choosing one that is in view
  scrolls the tabs to the start, and then on until it is in view again: the tabs jump under the mouse.
- **Jolt:** `ContentTabStrip::render`, which starts from the first tab when another is selected.
- **Fork:** scroll only as far as the chosen tab needs.

### Encodings lose their underscore in the popup

- **IntelliJ:** the names are the actions' texts (`ChooseFileEncodingAction.fillCharsetActions`), whose first underscore marks a
  mnemonic. So Shift_JIS reads "ShiftJIS", and nothing is found by typing its name.
- **Jolt:** `Target::item` in `encoding_choice.rs`.
- **Fork:** show the names as they are.

### Removing a row on the File Encodings page selects none

- **IntelliJ:** `PerFileConfigurableBase.doRemoveAction` selects the next row only after its question about what is in a folder was
  answered with Yes, and this page has no such question.
- **Jolt:** `FileEncodingsPage::remove`.
- **Fork:** select the next row, as other tables do.

### Cancelling a question on the File Encodings page loses the old encoding

- **IntelliJ:** applying the page asks how to change each file with another encoding (`EncodingProjectManagerImpl.setMapping`).
  Cancel leaves the file out of the new mapping, so it loses the encoding that it had too and is read in its folder's.
- **Jolt:** `EditorArea::ask_for_encodings` in `editor_area/encodings.rs`.
- **Fork:** keep the old encoding, and show it on the page again.

### Saving a file that was read in a wrong encoding loses characters

- **IntelliJ:** bytes that the encoding has no characters for become U+FFFD, or "?" when saved. A banner says that the encoding is
  wrong, but the text can be changed and saved all the same.
- **Jolt:** the same (`document::decode`, `FileFormat::encode`).
- **Fork:** keep such a file read-only until an encoding is chosen, or keep the bytes that weren't read.

### Tooltips of inspections end with a space

- **IntelliJ:** `DaemonTooltipWithActionRenderer.getHtmlForProblemWithLink` takes the link to the description out of an inspection's
  text, but not the space before it, so that the tooltip is about 4 points wider than its text needs.
- **Jolt:** `check_encodings` in `editor_area/encodings.rs`.
- **Fork:** trim it.

### Find Previous skips a match beside the caret

- **IntelliJ:** with the find bar closed, Find Previous takes one from the caret's offset, and the
  search back leaves out a match that ends at the offset (`FindUtil.searchBack`,
  `FindManagerBase.doFindString`). So of two matches side by side it skips one, and going on from
  the bottom misses a match at the very end of the text. The find bar's own search doesn't.
- **Jolt:** the same (`Editor::search_from` in `editor/find_next.rs`).
- **Fork:** take the last match that ends at or before the selection's start.

### The macOS keymap drops Find Next's F3

- **IntelliJ:** `Mac OS X 10.5+.xml` lists `FindNext` and `FindPrevious` twice, with F3 and ⌃L
  first and ⌘G later; `KeymapImpl.readExternal` puts each element, so the later one wins and F3
  and ⌃L are gone. Other actions listed twice (`EditorLineEnd`, `EditorLineStart`) only repeat
  themselves with more.
- **Jolt:** `Keymap::parse` in `crates/jolt-actions/src/keymap.rs`.
- **Fork:** merge the duplicate entries in the keymap.

### The diff's file counter and arrows count different files

- **IntelliJ:** in the Commit view's diff, Compare Previous and Next File move over every file of
  the changes tree (`ChangeViewDiffRequestProcessor.getSelectionStrategy`), while the Go to Changed
  File link between them counts only the file's group (`getGroupOrMultiSelectionListSelection`,
  registry `vcs.diff.preview.scope.navigation.to.group`): with one change and some unversioned
  files it reads "1 file", disabled, beside an enabled Compare Next File.
- **Jolt:** `CommitView::diff_chain` and `change_diff::counter` in `crates/jolt-workbench`.
- **Fork:** count what the arrows move over, or scope the arrows to the group too.

### The commit field's width depends on timing

- **IntelliJ:** `CommitChunkPanel` widens the line status popup's commit field from `DEFAULT_WIDTH`
  (255) towards `MAX_WIDTH` (660) with an `Animator` of 20 frames over 150 ms, each frame
  `(MAX_WIDTH - DEFAULT_WIDTH) / totalFrames * frame + DEFAULT_WIDTH` in integers. The last frame
  painted is at most the 19th (635), and `Animator` ends the cycle without painting when a tick
  comes late, so the field stops at 615 or 635 or less depending on the timer, never at 660.
- **Jolt:** `LineStatusPopup::widen` in `crates/jolt-workbench/src/line_status_popup.rs`, with the
  same frame selection (`jolt_ui::animator`).
- **Fork:** animate to the maximum width itself, whatever the frame timing.

### Places within four lines are one place

- **IntelliJ:** Back, Forward and Last Edit Location treat places in a file less than four lines apart as one
  (`TextEditorState.MIN_CHANGE_DISTANCE`), and keep a line and column that later edits don't move. In a short file Last
  Edit Location can seem to do nothing, and Back lands beside the place once lines were added above it.
- **Jolt:** `crates/jolt-workbench/src/place_history.rs`.
- **Fork:** let the places follow edits.

### A loading tree offers to cancel, and doesn't

- **IntelliJ:** the icon that turns in a tree's corner has the tooltip "Update is in progress. Click to cancel"
  (`Tree.updateBusy`), but no tree listens for the click.
- **Jolt:** `Tree::set_busy` in `crates/jolt-ui/src/tree.rs`.
- **Fork:** cancel, or say only that it's loading.

### A moving pointer keeps a tooltip up for good

- **IntelliJ:** `HelpTooltip` keeps one alarm (`popupAlarm`) for showing and hiding. Once the tooltip
  shows, every `mouseMoved` over its owner asks to show it again (`scheduleShow` with
  `ide.tooltip.reshowDelay`), which replaces the 10 second dismissal; the show then finds the tooltip
  up and does nothing. A tooltip whose owner the pointer keeps moving over never hides by itself.
  A cursor tooltip also stays where the pointer entered the owner, not where it rests.
- **Jolt:** `State::mouse_moved` and `schedule_show` in `crates/jolt-ui/src/help_tooltip.rs`.
- **Fork:** start the dismissal when the pointer stops, and place a cursor tooltip by where it rests.

### Buttons without an icon keep the icon's gap

- **IntelliJ:** `ActionButtonWithText.getFallbackIcon` returns `EmptyIcon.ICON_0` when the action has
  no icon. Because that icon is not null, the label layout still puts `iconTextSpace()` before the
  text. The run configuration selector ("Current File") is 6 pixels wider than its contents and its
  text starts 6 pixels late.
- **Jolt:** `SELECTOR_ICON_TEXT_GAP` in `main_toolbar.rs`.
- **Fork:** no gap without an icon.

### Small icon buttons ignore a quick press

- **IntelliJ:** `BaseButtonBehavior` has a `TimedDeadzone` of 150 ms: a press on an `InplaceButton` (the cross of a tag or a popup's
  title, the help icon) does nothing if the mouse came over the button less than that before.
- **Jolt:** not reproduced: `inplace_button.rs` and the others like it answer at once.
- **Fork:** keep it that way.

### The cross of a tag looks the same pressed as hovered

- **IntelliJ:** `InplaceButton` only has an icon for the mouse being over it, and `TagButton` itself doesn't change under the mouse or a
  press at all.
- **Jolt:** the same (`tag_button.rs`, `inplace_button.rs`).
- **Fork:** a hover and a pressed background for both, as toolbar buttons have.

### A toolbar button's cut text pushes its arrow out

- **IntelliJ:** `ActionButtonWithText.paintComponent` cuts a text that is too wide to the whole button's width and only then puts the
  arrow after it, so in a button narrower than it needs the arrow is cut off at the edge.
- **Jolt:** `ActionButtonWithText::place` in `crates/jolt-ui/src/action_button_with_text.rs`.
- **Fork:** keep the arrow's room when cutting the text.

### Trimmed run configuration names reach into the arrow's gap

- **IntelliJ:** `RedesignedRunConfigurationSelectorButton.layout` trims the name to the view rect,
  which leaves out the arrow but not `TEXT_ARROW_SPACE` before it. The preferred width counts that
  space, so a trimmed name can end 2 pixels closer to the arrow than an untrimmed one.
- **Jolt:** `compressed_texts` in `main_toolbar.rs`.
- **Fork:** trim to the room the preferred width gives the text.

### A name edited in a tree loses its icon, and is easily lost

- **IntelliJ:** a tree's editor (`DefaultTreeCellEditor` without a renderer, as shelved changes are renamed) covers the row's icon too,
  starts at least 100 px wide and doesn't grow with the text. A press elsewhere in the tree throws away what was typed, while the focus
  going elsewhere leaves the field open. A table keeps the text in both cases.
- **Jolt:** `crates/jolt-ui/src/tree/editing.rs`.
- **Fork:** keep the icon, start the field where the name starts, let it grow, and keep what was typed once the focus leaves.

### Trees scroll for an empty row

- **IntelliJ:** every `Tree` adds `ide.tree.additional.rows.count` (1) empty rows of `Tree.rowHeight`
  below its last row (`Tree.getPreferredSize`). The Settings tree's rows are 25 tall but the
  extra row is 24, so with the default tree the content ends 1px past a 573px viewport. A scroll
  bar appears that scrolls by one pixel, and its width also widens the left panel by 14px.
- **Jolt:** `TreeLayout::additional_height` and the Settings tree's minimum width.
- **Fork:** add the empty row only when the rows already overflow, or let it shrink to fit.

### The hint of a cut-off row has the scroll bar in its text, and stays with a row the mouse has left

- **IntelliJ:** the hint starts at the view's right edge (`AbstractExpandableItemsHandler.getVisibleRect`), where the overlay
  scroll bar shows while the view scrolls: the bar covers a letter or two in the middle of the row's text. The hint goes along
  with its row as that scrolls (`updateCurrentSelectionOnMoveOrResize`) and not to the row that is under the mouse then,
  which only a move of the mouse gives it (`handleMouseEvent`).
  It moves 10 ms after the last move of the row (`updateAlarm`), so a scroll without a pause leaves it where it was.
- **Jolt:** `jolt_ui::expandable_items`, `ExpandableItemsHandler::follow_owner` and `hover_key`. The hint moves with each frame,
  but macOS shows a moved window one or two refreshes of the screen after the frame, so it trails its row by up to 40 pixels in
  a flick. Drawing the frame and moving the window in one `CATransaction` is no way out: it often lined them up, but the frames
  then waited for a drawable, once for a second.
- **Fork:** hide the hint once the view scrolls and show the one of the row under the mouse about 100 ms after it stops. Or start
  it left of the bar, which leaves it trailing.

### A tree's width follows its scrolling

- **IntelliJ:** a tree is as wide as the rows in view, at least 20 from the first one on
  (`DefaultTreeUI.updateCachedPreferredSize`, `ide.tree.experimental.preferred.width`). Scrolling a wide row away takes the
  horizontal bar with it, moves the rows back to the left, and makes the tree 14 pixels lower.
- **Jolt:** `Tree::widest_row` in `crates/jolt-ui/src/tree.rs`.
- **Fork:** keep the width of all rows, measured in the background for large trees.

### Rows with several lines are higher than their text

- **IntelliJ:** a cell that breaks its text into lines is measured for less width than it is painted in
  (`MultilineTreeCellRenderer.getAvailableWidth` takes off the tree's right inset and 2 pixels more). The painted text then often needs
  fewer lines, and an empty one is left at the row's end. The text also reaches past the selection's right side.
- **Jolt** does the same (`Tree::measure_rows`, `MultilineCell::render`).
- **Fork** could measure and paint at one width, that of the selection.

### Every toolbar item reserves the expand icon's room

- **IntelliJ:** `AutoLayoutStrategy` lets each item except the last show only if the expand icon
  would still fit after it. So a toolbar can hide an item even though everything would fit without
  the icon.
- **Jolt:** `Placing::place_in_order` in `crates/jolt-ui/src/action_toolbar.rs`.
- **Fork:** reserve the icon's room only once something has to hide.

### Toolbars in other layouts are placed oddly

- **IntelliJ:** a toolbar with items of equal size on one line (`NoWrapLayoutStrategy`) adds its upper inset to the middle of its whole
  height, so the items are too low and their lower edge can be cut off. One in several lines (`WrapLayoutStrategy`) takes the width of
  a button at the end off every line, not only off the one that it is on, and can put it alone on a line. In a narrow one the lines
  are cut off, as they hold at least a third of the buttons.
- **Jolt:** the same, `Placing::place_in_order` in `crates/jolt-ui/src/action_toolbar.rs`.
- **Fork:** center the items between the insets, leave room only on the last line, and use as many lines as it takes.

### A wizard's help button is too high on Windows and Linux

- **IntelliJ:** in a dialog with steps, the help button is at the top of the row of buttons, 3 pixels above their middle
  (`AbstractWizard.createSouthPanel`, a `FlowLayout` without gaps). Cancel is at the left on macOS, unlike in other dialogs.
- **Jolt:** the same, `Wizard::render` in `crates/jolt-ui/src/wizard.rs`.
- **Fork:** center it, and place the buttons as in every other dialog.

### A floating toolbar can stay when the mouse has left

- **IntelliJ:** a floating toolbar hides 1.5 seconds after the mouse last moved over the editor. If the mouse is over the toolbar then,
  it stays, and nothing hides it until the mouse moves over the editor again (`TransparentComponentAnimator`). So it stays for good if the
  mouse goes from the toolbar right to another window.
- **Jolt:** the same, `FloatingToolbar::schedule_show` in `crates/jolt-ui/src/floating_toolbar.rs`.
- **Fork:** start waiting again as the mouse leaves the toolbar.

### A diff title's revision takes a pixel for a caret it hasn't

- **IntelliJ:** the revision in a diff side's title is a text pane (`ContentRevisionLabel`), whose
  preferred width Swing's text UI makes the text's plus the caret's, though the pane has no caret.
  The file path after it (`FilePathDiffTitleCustomizer`) starts a pixel further than the label's
  `ipadx` gap.
- **Jolt:** `text_metrics::TEXT_PANE_CARET_WIDTH`.
- **Fork:** size the revision by its text, or use a label.

### Diff markers' borders pass their fill by a pixel

- **IntelliJ:** `DiffLineMarkerRenderer` fills a change's part of the gutter up to the whitespace
  separator and draws its border lines with `drawChunkBorderLine`, whose `LinePainter2D` includes
  both ends, so an excluded change's border covers the separator's pixel while its fill stops
  short of it.
- **Jolt:** `Frame::paint_highlighters` in `jolt-editor`.
- **Fork:** draw the border over the fill's width.

### A diff preview's frame title keeps its first file

- **IntelliJ:** `EditorsSplitters` sets the frame's title from the selected tab as another tab is
  selected (`currentCompositeFlow`). A diff preview that moves to another file keeps its tab, so
  the title still names the file it showed first ("Repository Diff: lib.rs" over main.rs).
- **Jolt:** `Workbench::render`, which keeps `frame_title` until another tab is selected.
- **Fork:** update the title as the tab's title changes.

### Some of a comparison's settings are its own, others everyone's

- **IntelliJ:** in one popup, "Ignore Differences" changes all open comparisons, and "Highlighting Differences" only this one and those
  opened later (`TextDiffSettingsHolder.TextDiffSettings.highlightPolicy`). Choosing what is chosen already isn't taken as the new default,
  though another comparison may have changed that meanwhile. "None" is never the default.
- **Jolt:** the same (`ClipboardDiff::choose_setting`, `SimpleDiffViewer::set_highlight_policy`).
- **Fork:** one rule for both, or show which are for this comparison only.

### A comparison's settings differ by where it is

- **IntelliJ:** the log's comparison, the file histories', the Commit window's and all others each keep their own settings, except
  Align Changes, which is one for all (`TextDiffSettingsHolder.State.PLACES_MAP`). Nothing in the popup tells, and Settings | Tools |
  Diff & Merge changes the number of context lines only for "all others".
- **Jolt:** the same for the log and the histories (`DiffPlace` in `crates/jolt-settings/src/text_diff.rs`).
- **Fork:** one set for all, with only the collapsed fragments apart.

### Collapsing unchanged fragments reaches other comparisons late

- **IntelliJ:** the switch folds or unfolds the comparison it is used in at once. Others that are open, and any after the number of
  context lines changed, follow when they compare their texts again, as after an edit
  (`TextDiffViewerUtil.ToggleExpandByDefaultAction`).
- **Jolt:** the same (`crates/jolt-workbench/src/diff_viewer/folding.rs`).
- **Fork:** fold all open comparisons at once.

### Aligned changes slip apart where lines wrap

- **IntelliJ:** the empty rows of Align Changes (`AlignedDiffModel`) are counted by change. Where a change is empty on one side and the
  lines before it wrap differently, the rows for the change come before those for the wrapping, so the two sides don't meet. A last
  line that wraps counts as one row.
- **Jolt:** the same (`gaps` in `crates/jolt-workbench/src/diff_viewer/aligning.rs`).
- **Fork:** first the rows for the wrapping, then those for the change; count all rows of the last line.

### Aligned changes left out of a commit look included between the sides

- **IntelliJ:** a change left out of the commit has a paler look, but with Align Changes the divider fills it as any other
  (`DiffDividerDrawUtil`, `processAligned`).
- **Jolt:** the same (`crates/jolt-workbench/src/diff_viewer.rs`).
- **Fork:** keep the paler look there.

### Highlighting that is off reads "Differences ignored" in the Commit window

- **IntelliJ:** a comparison with nothing highlighted says "Differences highlighting is off". One with check boxes for the commit says
  "Differences ignored" instead (`LocalTrackerDiffUtil.getStatusText` doesn't ask for the setting).
- **Jolt:** the same (`ClipboardDiff::status_text`).
- **Fork:** the first text for both.

### Rollback takes all of a file that is partly ticked

- **IntelliJ:** with some of a file's changes ticked for the commit, Rollback ticks the file whole in its dialog, and rolls back also
  what was left out (`RollbackWorker` knows parts only by their changelists, and there is one).
- **Jolt:** the same (`rollback_dialog.rs`).
- **Fork:** roll back only the ticked changes, or say that all of them go.

### Typing in a change ticks lines that were left out

- **IntelliJ:** once single lines of a change were ticked or unticked for the commit, typing in the change ticks all of it, even if none of
  its lines was (`PartialDocumentTrackerHandler.onRangesChanged` only leaves out what is wholly `Excluded`, and says so in a to-do).
- **Jolt:** the same (`Tracker::update` in `partial_changes.rs`).
- **Fork:** keep the lines' ticks, with new lines like those around them; at least leave a change out that had none.

### Rollback overwrites a new file where a removed one was

- **IntelliJ:** rolling back a removed or moved file writes it over a new one at its path, and brings a folder back in the place of a new file
  with its name. The new ones aren't under version control and the dialog doesn't name them (`GitRollbackEnvironment`, `git checkout
  HEAD`); only Local History has them then.
- **Jolt:** the same (`Repository::rollback`), without a Local History.
- **Fork:** name them in the dialog, or move them to the trash.

### Patches without lines around a change add a line break at the end

- **IntelliJ:** with no lines around the changes (`patch.context.line.count` 0), a patch that adds lines to the end of a text whose last line
  loses its break can't tell, and applying it leaves a line break too many (`PlainSimplePatchApplier.handleLastLine`).
- **Jolt:** the same (`apply_exactly` in `patch_applier.rs`), but it always writes three lines around, and has no setting for it.
- **Fork:** look at the added line's mark as well.

### Staging a change from the gutter can't be undone

- **IntelliJ:** Stage and Unstage in the popup change the text of the index, whose undo steps are its own
  (`git.stage.separate.undo.stack`). ⌘Z in the editor takes back an earlier edit of the file, or asks to undo the last caret move.
- **Jolt:** the same (`editor_area/stage_changes.rs`).
- **Fork:** a step in the editor's undo, or Undo in the popup.

### Staged marks grow less under the mouse

- **IntelliJ:** a hovered mark widens by 3 pixels, but with the staging area by one on each side (`GitStageLineStatusTracker`'s
  renderer paints them on its own). A removal that is partly staged is the classic UI's triangle, half filled.
- **Jolt:** the same (`crates/jolt-editor/src/line_status/painting.rs`).
- **Fork:** one look for all marks, with a sign for those staged.

### A change's popup starts in the middle of a line beside a fold

- **IntelliJ:** the popup starts at the x of the first character of the caret's line, wherever the caret is
  (`LineStatusMarkerPopupService.showPopupAt`). With that character in a fold it is the fold's x, though the change is elsewhere.
- **Jolt:** the same (`Editor::line_status_anchor_x`).
- **Fork:** always at the text's left.

### A change chosen by lines counts as many

- **IntelliJ:** once a line of a change is ticked on its own, the tree and the comparison count each of the change's lines, gone and
  new, as a change: "3 of 11 changes" for three lines in four changes (`countAffectedVisibleChanges`).
- **Jolt:** the same (`Taken::count` in `partial_changes.rs`).
- **Fork:** count changes, with those in parts named apart.

### Shortened diff titles keep a trailing space

- **IntelliJ:** `DiffEditorTabTitleProvider.shorten` cuts a title of 30 characters or more before
  its parenthesis, keeping the space before it ("main.rs " from "main.rs (/path/src)"), which the
  frame's title shows too.
- **Jolt:** `change_diff::tab_title`.
- **Fork:** trim the cut title.

### Dialogs on older layout managers

- **IntelliJ:** older dialogs are GUI Designer forms (`.form` files) laid out by `GridLayoutManager`
  (`platform/forms_rt`). Among them are `GitTagDialog`, `GitResetDialog` and `GitUnstashDialog`. Others
  are hand-built on MigLayout (`GitPullDialog`, `GitMergeDialog`, and the `CmdLabel` rows they share
  with `GitRebaseDialog`) or on `GridBagLayout` (the Branches popup's row renderer). Newer dialogs use
  the Kotlin UI DSL (`panel { }`), whose gaps come from `IntelliJSpacingConfiguration`. Each layout
  manager spaces and sizes components by its own rules, so spacing differs from dialog to dialog.
- **Jolt:** `form_layout` follows the UI DSL. The Pull and Merge dialogs reproduce MigLayout's gaps
  (`git_options::GAP`). The Branches popup reproduces GridBag's integer centring (`branches_popup`).
  `jolt_ui::grid_layout_manager` ports `GridLayoutManager` for the GUI Designer dialogs, quirks
  included:
  - row and column stretches are ignored (always 1);
  - a component's own maximum size is ignored (only the constraints' counts);
  - below the minimum size, cells don't shrink and items spill outside the container;
  - a nested grid laid out with its parent (`useParentLayout`) adds a gap after every cell it
    spans and ignores its own place inside the cell.
- **Fork:** rebuild these dialogs on `form_layout`, with one spacing configuration, and drop the
  older layout managers.

### Define Remote doesn't show why it stays open

- **IntelliJ:** `GitDefineRemoteDialog.doOKAction` runs `git ls-remote`; when that fails it moves
  the focus to the URL field and calls `startTrackingValidation`, which does nothing in a dialog
  built on a `DialogPanel` (`DialogWrapper.continuousValidation` is false there). The dialog stays
  open with no error until OK is pressed again, which shows the error and checks the URL again.
- **Jolt:** `remotes_dialog` keeps each field's status as `DialogPanelValidator` does and shows
  the URL error only at the next OK.
- **Fork:** show the error as soon as the check fails.

### Reset Head never reports an invalid commit

- **IntelliJ:** `GitResetDialog.validateFields` sets the error text and disables Reset when the
  commit failed validation, then goes on to clear the error and enable Reset again (there is no
  `return`), so the dialog never shows the error.
- **Jolt:** `reset_dialog` keeps Reset enabled and shows no error, as the dialog does.
- **Fork:** show the error and keep Reset disabled until the commit is valid.

## Markup

### HTML in texts

- **IntelliJ:** many UI texts are HTML, rendered by Swing's HTML views (`BasicHTML`, `JEditorPane`)
  with the JDK's line breaking:
  - notification titles and contents (`<b>`, `<br/>`, `<code>`, `NotificationsUtil.buildHtml`'s
    emulated title);
  - validation messages (`<br>`) and dialog messages;
  - `<html>` labels and tooltips;
  - the UI DSL's comments and their links.
  Code that builds these texts has to escape raw text (`HtmlChunk.text`, `escapeXmlEntities`), and
  layout depends on the HTML views' metrics.
- **Jolt:** parses the subset it meets:
  - `notification_balloon` reads `<b>`, `<br>` and entities, with `escape_html` for raw text;
  - tool window balloons take `<b>` and `<code>`;
  - validation popups split at `<br>`;
  - `form_layout` comments read `<br>` and `<a>`.
  Callers such as `branch_actions`, `rebase_process` and `update_process` escape their texts.
- **Fork:** remove HTML everywhere. Carry texts as structured runs (style, code, link, line break)
  from where they are made to where they are drawn, with no escaping or parsing, and lay them out
  with the one text layout.

### Status bar: small oddities of its widgets

- **IntelliJ:** (`IdeStatusBarImpl`, `WidgetEffectRenderer`, `CodeStyleStatusBarPanel`)
  - The indents' text doesn't brighten under the mouse as the other widgets' texts do, nor turn grey in a read-only file.
  - A pressed widget looks like a hovered one in the Islands themes.
  - Each window has an order of its own once it is open: widgets dragged in one keep their places in the others, and the last window in
    which one is dragged decides for all that open later.
  - A widget's place counts those that have nothing to show, so it shifts as other widgets are turned on or off.
  - The ring of the focus stays around the place of a task's cancel button, which is empty while the task stops.
- **Jolt:** the same (`crates/jolt-workbench/src/status_bar.rs` and `status_bar/`, `progress_panel.rs`).
- **Fork:** one look for all texts, a pressed look, one order for all windows kept by neighbors rather than by numbers, and the focus passed
  on as the button goes.

## Appearance

### The list of open-source software has its own font and colors

- **IntelliJ:** the page behind About's "open-source software" asks for a list of system fonts, "Segoe UI" first, at 14 points. On macOS Swing
  finds none of them and takes Java's default, Lucida Grande. The names' and licenses' colors are two blues that no other link has
  (`LibraryLicensesListGenerator`, `AboutDialog.showOssInfo`).
- **Jolt:** the same (`crates/jolt-ui/src/software_list.rs`).
- **Fork:** the UI's font and link color, and a search field over the 400 rows.

### A table's columns don't move by the last pixels they give up

- **IntelliJ:** where a table's columns have more width than fits, Swing takes a share from each in whole pixels, and what is still
  missing one by one from the first column on, without moving the columns after it. So the column after it is a pixel too far right.
- **Jolt:** the same (`plain_table` in `crates/jolt-ui/src/documentation_pane.rs`).
- **Fork:** columns side by side.

### The overlay scroll bar's thumb never hides in a modal dialog

- **IntelliJ:** `MacScrollBarAnimationBehavior` hides the overlay thumb 700 ms after it moved, in a
  coroutine dispatched in `ModalityState.defaultModalityState()` taken when the bar was made. A
  `DialogWrapper` builds its content in `init`, before `show` enters its modality, so its bars hide in
  the modality outside it: the hide can't run while the dialog is open, and a thumb that showed once
  (when the bar was laid out, or after a scroll) stays until the dialog closes. Bars in the frame
  likewise keep their thumb while any modal dialog is open.
- **Jolt:** `jolt_ui::scrollbar::Scrollbar` records `jolt_ui::dialog::modal_dialogs()` when made, and
  its hide waits while more modal dialogs are open; `DialogWrapper`, `AlertDialog` and the Settings
  dialog hold a `ModalGuard` from before their content's window opens.
- **Fork:** hide the thumb in the modality current when it moved, so dialog scroll bars fade as the
  frame's do.

### Project colour assigned in opening order

- **IntelliJ:** a project's colour is the next one in a global rotation when it is first opened,
  stored in its `.idea/workspace.xml` (`ProjectColorInfoManager`). The same project gets different
  colours on different machines.
- **Jolt:** reads the stored index. Without one, it picks a colour from a hash of the name, and
  writes nothing.
- **Fork:** derive the colour from the project (a hash of its path or name) unless the user chose one.

### The split of two docked windows drifts

- **IntelliJ:** each time a second tool window shows on a side, the share it had is taken half a pixel too large to get the same size
  back (`ToolWindowManagerImpl.getAdjustedRatio`), and saved. The divider moves by a pixel with every showing.
- **Jolt:** the same (`adjusted_ratio` in `crates/jolt-workbench/src/workbench/docked_areas.rs`).
- **Fork:** save the share only when the user drags the divider.

### Tool window header buttons 26×24

- **IntelliJ:** the header toolbar buttons are 26×24, while other toolbar buttons are square, so the
  hover background is not square. Not yet traced to its source.
- **Jolt:** uses 26×26. The icons sit in the same place, so only the hover shape differs.
- **Fork:** decide one size.

### Theme settings gear follows the applied setting

- **IntelliJ:** the gear beside "Sync with OS" (`PreferredLafAndSchemeAction`) is enabled from
  `LafManager.autodetect`, the applied setting, not the check box. Ticking the box leaves the gear
  disabled until Apply.
- **Jolt:** the toolbar cell in `pages/appearance.rs` reads `ThemeSync`.
- **Fork:** enable the gear from the check box.

### The popup of the log's options has no entry for what it switches on

- **IntelliJ:** turning on Show Diff Preview in the changes' View Options leaves the popup without Diff Preview Location until it is
  opened again. Turning it off there leaves that entry greyed (`ActionPopupStep` keeps the items it was made with).
- **Jolt:** the same (`ListPopup::update_items`).
- **Fork:** always show the entry, disabled while there is no preview.

### Log columns measured once

- **IntelliJ:** `VcsLogGraphTable.getColumnWidthFromData` sizes the author and date columns from
  their rows' texts once, when at least half of the first rows have loaded (`myInitializedColumns`).
  Only changed filters or a column reset measure again. The texts are measured in the row's style,
  so the width depends on whether `VcsLogCommitsHighlighter` already knew the current user and
  bolded their names at that moment: a 1px difference between the first open of a repository and
  later starts. The date column keeps the width of the relative dates ("9 minutes ago") it was
  measured with, however they change after.
- **Jolt:** `GitLogView::column_widths`, cached in `measured_columns`, measures once in the steady
  state (the user known, their names bold).
- **Fork:** size the columns from what they show, again when the dates' texts change.

### Project icon initials

- **IntelliJ:** `AvatarUtils.getNewUiFont` asks for JetBrains Mono with `TextAttribute.WEIGHT_DEMIBOLD`,
  but a Java `Font` turns bold only from `WEIGHT_BOLD`, so the initials draw in the regular face.
  `generateColoredAvatar` draws them into a `BufferedImage`, where macOS doesn't smooth text, so they
  are also thinner than any text drawn on screen.
- **Jolt:** `AvatarIcon` in `avatar_icon.rs` draws the regular face into an image too, as text of an SVG document.
- **Fork:** draw the initials in the demibold face it asks for, smoothed as the rest of the UI.

### Notification content wraps at 312 pixels

- **IntelliJ:** `NotificationsManagerImpl.createBalloon` wraps content wider than `MaxWidth` in a
  `<div style="width:240px">`, but its editor kit leaves Swing's CSS without W3C length units, so
  a `px` is 1.3 pixels and the text wraps at 312.
- **Jolt:** `MAX_WIDTH_STYLE` in `jolt-ui/src/notification_balloon.rs` is 240 × 1.3. The same
  scale makes `JBHtmlPane`'s inline code padding (`padding: 1px 4px`) 1 and 5 pixels once
  `InlineViewEx` truncates it: `CODE_PADDING_X` in `jolt-ui/src/tool_window_balloon.rs`.
- **Fork:** pick the wrap width and the padding on purpose.

### Pruned branches on one line

- **IntelliJ:** `GitFetchSupportImpl.RepoResult.prunedRefs` joins one remote's pruned branches with
  newlines, which the notification's HTML shows as spaces, so they run together on one line.
- **Jolt:** `fetch_message` in `jolt-workbench/src/git_operations.rs` joins them with spaces.
- **Fork:** one branch a line.

### Underlines ignore the font on macOS

- **IntelliJ:** `EffectPainter2D.paintUnderline` takes the underline's offset and thickness from
  the font's `LineMetrics`. On macOS the JDK's fonts (`CFont`) don't read them from the font
  file but use its generic metrics: a twelfth of the size thick, two thirds of that below the
  baseline. Inter's own underline sits 2 pixels below the baseline at 13, IntelliJ draws it 1 below.
- **Jolt:** `fonts::underline_metrics` in `jolt-ui` returns the generic metrics on macOS and the
  `post` table's elsewhere, as the JDK does; `FontMetrics::underline` applies IntelliJ's rounding.
- **Fork:** use the font's underline on every platform.

### Lines break inside times and addresses

- **IntelliJ:** Swing's HTML views break lines with the JDK's line `BreakIterator`, which allows a
  break after a word's closing punctuation: "8:36 am" can break after "8:", and
  "demo@example.com" after "example.".
- **Jolt:** `breaks_between` in `jolt-ui/src/wrapped_text.rs` follows the same rules.
- **Fork:** break with Unicode's line breaking algorithm (UAX #14), which keeps those together.

### The log's text popup doesn't always suggest branches

- **IntelliJ:** in the Branch filter's Select… popup nothing is suggested after a separator at the very start of the text or right
  behind one of another kind: the prefix is searched from the place after the last separator only if that isn't 0
  (`BranchFilterPopupComponent.getCompletionPrefixProvider`). A `-` or `/` typed at the end of the text doesn't open the list,
  though it does further on in it: the text isn't parsed again yet when `TypedAutoPopupImpl.isAutoPopup` looks for an element there.
- **Jolt:** the same (`typed_branch` in `log_filters.rs`, `pop_up_for_typed` in `completion.rs`).
- **Fork:** look behind any separator, and open the list for every character that can be in a name.

### Empty reference rows in the push dialog's commit details

- **IntelliJ:** `PushLog` shows a commit in a `CommitDetailsPanel` but only calls `setCommit`, never
  `setRefs`, so its two reference panels stay visible and empty, and each takes the column's
  minimum row height (`INFO_PANEL_MIN_HEIGHT`, 17). The panel sits straight in a scroll pane, which
  stretches it to the viewport, and the rows share the extra height, so the hash and author line
  drifts down as the pane grows.
- **Jolt:** `commit_details::render_in` with `refs_set` false and the viewport's height, from
  `PushDialog::render_details`.
- **Fork:** hide the empty panels and keep the details at the top.

## Search

### The name matcher splits characters outside the BMP

- **IntelliJ:** `MinusculeMatcherImpl` works on UTF-16 units. A character outside the Basic
  Multilingual Plane (an emoji, say) is two surrogate halves to it, neither a letter, digit nor cased,
  and `NameUtilCore.isWordStart` looks at the unit before a letter, so any letter after such a
  character starts a word.
- **Jolt:** `jolt_ui::name_matcher` matches on UTF-16 units the same way, reporting fragments as
  character indexes.
- **Fork:** match on code points.

## Editing

### Enter before a value in JSON goes past it

- **IntelliJ:** Enter anywhere at or in a value moves on to the next line after it, with a comma: `"a": |5` becomes `"a": 5,` and a new
  line (`handleJsonValue` in `json/src/com/intellij/json/editor/JsonEnterHandler.java`). A long string can't be broken either.
- **Jolt:** the same (`enter_in_json` in `crates/jolt-editor/src/smart_keys/json.rs`).
- **Fork:** break the line before the value; go past it only from inside or after it.

### Enter after two blanks in a Markdown list leaves the list

- **IntelliJ:** two blanks at a line's end make a line break, so Enter there starts no new item. The next line starts at the margin,
  though, not below the item's text (`isAtMarkdownHardLineBreak` in
  `plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListEnterHandlerDelegate.kt`).
- **Jolt:** the same (`enter_in_item` in `crates/jolt-editor/src/smart_keys/markdown.rs`).
- **Fork:** go to where the item's text starts, as ⇧Enter does.

### Markdown lists get new numbers from a greyed option

- **IntelliJ:** "List numerating: With previous number" greys "Renumber list when typing", but if that was on, Tab, Backspace and a blank
  after a marker still give new numbers. "With '1.'" only holds for Enter; the others count up (the callers of `renumberInBulk` in
  `plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/`).
- **Jolt:** the same (`renumber_lists` in `crates/jolt-editor/src/editor/smart_typing.rs`).
- **Fork:** one rule for all keys, by the chosen numbers.

### A bulleted list turned into tasks has them all done

- **IntelliJ:** choosing Checkmark List in a list writes `[x]` before each item, while the same button makes `[ ]` of plain lines
  (`processListElement` and `createMarkerText` in
  `plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListActionGroup.kt`).
- **Jolt:** the same (`crates/jolt-editor/src/markdown_styling/lists.rs`).
- **Fork:** write `[ ]` in both cases.

### A heading's signs in the middle of a line

- **IntelliJ:** with the caret in a link inside a paragraph, a heading level goes before the link, not before the line: `see ## [a](b)`,
  which is no heading (`findParent` in
  `plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelImpl.kt`).
- **Jolt:** the same (`crates/jolt-editor/src/markdown_styling/headings.rs`).
- **Fork:** put the signs at the start of the paragraph's line.

### The button for a heading's level looks pressed for all text

- **IntelliJ:** "Normal" is a level too, so the first button of the toolbar over Markdown's selected text always looks pressed
  (`SetHeaderLevelAction.updateWithChildren` in the same folder).
- **Jolt:** the same (`markdown_buttons` in `crates/jolt-editor/src/editor/markdown_toolbar.rs`).
- **Fork:** mark it only in a heading.

### The words that end a block in a shell script stay where they are typed

- **IntelliJ:** Enter goes in after `do` and `then`, but typing `done`, `fi`, `else` or `esac` leaves them there; only `}` moves back
  (`plugins/sh/core/src/com/intellij/sh/formatter/ShLineIndentProvider.java` knows only the line before).
- **Jolt:** the same (`crates/jolt-editor/src/smart_keys/words.rs`); in Ruby, which IntelliJ's open-source part has no support for,
  `end` and the others move.
- **Fork:** let `closed_by_word` do it for shells too, once the word is finished, as `fi` also starts `find` and `file`.

### Go to a column inside a tab

- **IntelliJ:** Go to Line with a column in the middle of a tab puts the caret there, though it otherwise can't stand inside tabs. In
  a tab that starts its line it goes to the line's start (`EditorCoordinateMapper.logicalToVisualPosition`).
- **Jolt:** `go_to_line` in `crates/jolt-editor/src/editor/go_to_line.rs`.
- **Fork:** the nearer end of the tab, for all of them.

### An editor in a dialog keeps room for a widget that never shows

- **IntelliJ:** the inspection widget over the scroll bar stays empty in a modal dialog, as its updates wait for the dialog to close
  (`EditorMarkupModelImpl.trafficLightIconUpdateQueue`). Its room stays free, as over the Stash dialog's message.
- **Jolt:** `crates/jolt-editor/src/editor.rs`.
- **Fork:** show the widget there too.

### A fast drag from the gutter's icons selects from the old caret

- **IntelliJ:** a drag from the icon area selects from the start of the pressed line, but notes that only while the pointer is
  over the gutter (`myDragOnGutterSelectionStartLine` in `EditorImpl.processMouseDragged`). If the first move already lands in
  the text, it selects from where the caret was.
- **Jolt:** `drag_from_gutter` in `crates/jolt-editor/src/editor/gutter_mouse.rs`.
- **Fork:** always from the pressed line.

### Typing over a selection in overwrite mode takes one more character

- **IntelliJ:** with something selected in overwrite mode, a typed character replaces the selection and also the character after it
  (`EditorModificationUtilEx.insertStringAtCaretNoScrolling` deletes the selection, then overwrites as usual).
- **Jolt:** `overwrite` in `crates/jolt-editor/src/editor/overwriting.rs`.
- **Fork:** replace only the selection, as other editors do.

### Enter in overwrite mode deletes the selection but breaks no line

- **IntelliJ:** Enter in overwrite mode only goes to the next line, but what is selected is deleted first
  (`EnterHandler.executeWriteActionInner`, then `EnterAction.insertNewLineAtCaret`). In an empty file it does nothing.
- **Jolt:** `go_to_next_line` in `crates/jolt-editor/src/editor/overwriting.rs`.
- **Fork:** leave the selection's text alone, or break the line as in insert mode.

### Sticky selection loses text and copies instead of cutting

- **IntelliJ:** nothing removes the selection while it is sticky (`CaretImpl.removeSelection`), and actions that count on that go
  wrong. Start New Line and Start New Line Before move the caret, which selects, and Enter then deletes it. Cut copies, which ends
  the selection, and then has nothing to delete. A double click extends the selection there is instead of selecting the word.
- **Jolt:** not reproduced: these do what they are called (`crates/jolt-editor/src/editor/sticky_selection.rs`).
- **Fork:** nothing to do.

### The caret glides also when another editor's text is dragged over it

- **IntelliJ:** a caret moved by dragging is where the mouse is at once (`EditorCaretMutator.setMouseIsInDrag`), but only in the
  editor that the drag started in. In another one the caret that shows where the text would go glides after the mouse.
- **Jolt:** `drag_kept` in `crates/jolt-editor/src/editor/drag_text.rs`.
- **Fork:** at once in every editor.

### Text dropped past a line's end goes to the end

- **IntelliJ:** with the caret allowed after a line's end, text dragged within an editor and dropped there goes to the line's end,
  though the caret showed another place. Text from another editor goes where it is dropped, after added spaces
  (`EditorImpl.handleDrop` keeps only the caret's offset for its own text).
- **Jolt:** `drop_text` in `crates/jolt-editor/src/editor/drag_text.rs`.
- **Fork:** where it is dropped, for both.

### Undo moves the caret before it undoes

- **IntelliJ:** if the caret or the selection isn't where the last change left it, the first Undo only takes it back there
  (`UndoRedo.execute`), so undoing takes twice as many key presses after looking around. An advanced setting turns it off
  (`editor.undo.transparent.caret.movement`).
- **Jolt:** `take_carets_back` in `crates/jolt-editor/src/editor/undoing.rs`.
- **Fork:** only if the change is out of view.

### Undo's name after copying a change in a comparison

- **IntelliJ:** after the shortcut that copies the selected changes, the Edit menu says "Undo null selected changes": the action has
  no text yet when its shortcut performs it (`SimpleDiffViewer.ApplySelectedChangesActionBase`). After a click on the arrow it is
  only "Undo": the click runs in the editor's own unnamed command, which "Replace change" gets lost in
  (`EditorImpl.runMouseReleasedCommand`).
- **Jolt:** the same (`copy_selected` and the arrows in `crates/jolt-workbench/src/diff_viewer.rs`).
- **Fork:** "Undo Revert Change" for both, or whatever the arrow's tooltip says.

### Annotations on the left of a comparison react beside themselves

- **IntelliJ:** the left side's gutter is mirrored, but the mouse is looked for where the columns would be without that
  (`EditorGutterComponentImpl.getProviderAtPoint`, `InlineDiffFromAnnotation.mouseIsInsideAnnotationArea`): the hand, the tooltip
  and the marks also show over the line numbers, and not over the end of the columns. A click needs both places.
- **Jolt:** the same, in `annotations_x` (`crates/jolt-editor/src/editor/annotations.rs`).
- **Fork:** react where the columns are.

### The commit numbers of annotations can't be clicked

- **IntelliJ:** every column of the annotations has a tooltip and leads to the commit, but the commit number's has neither
  (`HistoryIdColumn` keeps `AnnotationFieldGutter`'s empty answers).
- **Jolt:** the same (`is_inert` in `crates/jolt-workbench/src/annotate.rs`).
- **Fork:** let it do what its neighbours do.

### Annotate Revision looks for the line in the wrong text

- **IntelliJ:** it takes the line's number in the committed text, but looks for that number in the text of the editor, which may have
  lines added or removed above (`AnnotateRevisionActionBase.translateLine`). With uncommitted changes the caret then goes to another line.
- **Jolt:** the same (`annotate_revision` in `crates/jolt-workbench/src/annotate/menu.rs`).
- **Fork:** look for the line that was clicked on.

### Annotate Revision opens the same revision again and again

- **IntelliJ:** each use makes a new file (`VcsVirtualFile` equals only itself), so one revision can have many tabs of one name. Open
  Repository Version goes to the tab there is (`ContentRevisionVirtualFile.create`).
- **Jolt:** the same (`RevisionTab` in `crates/jolt-workbench/src/editor_area/revision_files.rs`).
- **Fork:** go to the tab there is.

### Moving a last line without a line break adds one

- **IntelliJ:** Move Line Up on the text's last line first gives it a line break (`insertLineBreakInTheEndIfMissing`), and keeps it.
- **Jolt:** `crates/jolt-editor/src/line_actions.rs`.
- **Fork:** leave the text's end as it was.

### A new block comment leaves the caret inside of its selection

- **IntelliJ:** the comment's signs are put around the selection, which grows by them, but the caret stays before the last one
  (`CommentByBlockCommentHandler`), so the next move with Shift starts from the other end or from there.
- **Jolt:** `crates/jolt-editor/src/comments.rs`.
- **Fork:** move the caret to the selection's end.

### A comment in HTML is commented out again

- **IntelliJ:** Comment with Block Comment on the selected text of a comment wraps it once more (`<!-- <!--one--> -->`), which isn't
  valid HTML. Languages with a `CodeDocumentationAwareCommenter` refuse.
- **Jolt:** `crates/jolt-editor/src/comments.rs`.
- **Fork:** refuse in HTML too.

### Sort Lines compares UTF-16 code units

- **IntelliJ** uses Java's natural string order in `SortLinesAction.java` (`Arrays.parallelSort`).
  Supplementary characters therefore sort before BMP characters from U+E000 onwards. For example,
  a line starting with 😀 sorts before one starting with a fullwidth A (Ａ).
- **Jolt** compares `encode_utf16()` iterators in `jolt_editor::line_actions::permute` to keep that order.
- **Fork** could use Rust's string ordering for Unicode scalar order, or offer a natural sort option
  for lists containing numbers.

### Web search overwrites the clipboard

- **IntelliJ** calls the copy provider before searching for the selected text in
  `platform/platform-impl/src/com/intellij/ide/actions/SearchWebAction.java`.
- **Jolt** reproduces the clipboard change in `EditorArea::perform`. It uses HTTPS
  for the browser URL and preserves `URLUtil.encodeURIComponent` escaping.
- **Fork** could send the selection straight to the browser and preserve the clipboard.

### Generate opens an empty list in a plain text file

- **IntelliJ** checks for registered children of GenerateGroup in `GenerateAction.java`
  before filtering them for the editor. `ActionStepBuilder` then inserts “Nothing here”.
- **Jolt** shows the same selectable filler in `EditorArea::perform` via `list_popup::empty_menu`.
- **Fork** could disable Generate when there are no applicable providers.

### Clipboard history can paste a purge marker

- **IntelliJ** counts UTF-16 units for string selections. When history exceeds its memory
  budget, `CopyPasteManagerEx.deleteAfterAllowedMaximum` keeps the newest item and small entries.
  `CopyPasteManagerWithHistory.createPurgedItem` replaces older large entries with the literal
  string `<purged>`, which remains selectable in `ContentChooser`.
- **Jolt** follows this rule in `jolt_ui::clipboard::History::remember`.
- **Fork** could count retained bytes and remove purged entries or make them informational rows.

### A manual fold drops a trailing line break

- **IntelliJ** trims the final newline in `platform/foldings/src/com/intellij/codeInsight/folding/impl/CollapseSelectionHandler.java`.
  Collapsing whole lines leaves the following line on its own row.
- **Jolt** trims the line ending in `jolt_editor::editor::projection`, including both halves of CRLF.
- **Fork** could offer a literal range fold when the line break is part of the intended selection.

### The Project tree's expand and collapse buttons operate on different scopes

- **IntelliJ** uses the Expand All icon for `ExpandRecursivelyAction.kt` in
  `platform/lang-impl/src/com/intellij/ide/projectView/actions`. It expands only the selection.
  The adjacent Collapse All uses `AbstractProjectViewPane.createTreeExpander` and
  `platform/platform-api/src/com/intellij/util/ui/tree/TreeUtil.java` to keep a lone root open
  and move a deep selection up to its top-level ancestor.
- **Jolt** follows these rules in `ProjectView::expand_selected` and `Tree::collapse_to_top`.
- **Fork** could give branch expansion a distinct icon, disable it on files and offer a matching
  collapse-branch action.

### Opening a new permanent tab also closes an unrelated preview

- **IntelliJ** calls `trimToSize` after inserting any new tab in
  `platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt`.
  The previous preview closes even below the tab limit. Selecting an existing permanent tab
  leaves the preview open.
- **Jolt** follows that distinction in `jolt_workbench::editor_area::EditorTab::open`.
- **Fork** could keep the preview until the next preview request, so opening a different file
  explicitly never interrupts a comparison.

### File nesting flattens chains and treats suffixes differently from names

- **IntelliJ** matches suffixes without regard to case, but keys the remaining filename
  by its exact spelling. In `platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingBuilder.java`,
  a child loses its own children and transitive rules group descendants under the outermost file.
- **Jolt** follows this in `project_view::presentation` when building the suffix rules and grouping siblings.
- **Fork** could follow the volume's case sensitivity and offer a recursive grouping mode with cycle detection.

### Disabling file nesting ignores edits to the rule table

- **IntelliJ** saves the enable flag for the project but only writes the application-wide rules when
  enabled, in `platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingInProjectViewDialog.java`.
- **Jolt** follows that split in `ProjectView::open_nesting`, including when Reset to Default was clicked.
- **Fork** could separate editing the shared rules from enabling them in a project.

### Modified tabs lose their dot on hover

- **IntelliJ** replaces the modified marker with the close action on hover when marking is enabled,
  in `platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/tabActions/CloseTab.kt`.
- **Jolt** uses that swap in `EditorArea::render_tab`, with marking enabled by default.
- **Fork** could keep an independent marker visible while the pointer is over the tab.

### Indent guides follow the enclosing indentation level

- **IntelliJ** starts a guide at the preceding indentation when the next line increases by more
  than one column. It skips column zero. See
  `platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/indentGuide/IndentGuides.java`.
- **Jolt** follows that rule in `crates/jolt-editor/src/editor/indent_guides.rs`. It avoids
  extra guides on aligned text. A one-space nesting step also gets no guide.
- **Fork** could support single-column indentation when the user explicitly selects that style.

### Sticky lines lose the hover after scrolling

- **IntelliJ:** after a scroll no sticky line is highlighted under the mouse until it enters another one, though a click still works
  (`StickyLineComponent.setLine` in `platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLineComponent.kt`).
- **Jolt:** `crates/jolt-editor/src/editor/sticky_lines.rs`.
- **Fork:** highlight the line that is under the mouse.

### Sticky lines draw the selection as if unfocused

- **IntelliJ:** what is selected has the color for editors without the focus, also in the one with it, and the lines always show
  their start, however far the text is scrolled sideways (`paintStickyLine` in the same file).
- **Jolt:** `crates/jolt-editor/src/editor/sticky_lines.rs`, `sticky_frame`.
- **Fork:** the selection's usual color.

### One sticky line per row, the first scope's

- **IntelliJ:** when several blocks start on one row, only the first counts; if that ends early, the row doesn't stick for the longer
  one (`VisualStickyLines.kt` in the same folder).
- **Jolt:** `crates/jolt-editor/src/editor/sticky_lines.rs`.
- **Fork:** let the one that ends last count.

### Scrolling to the caret expects the sticky lines of the old place

- **IntelliJ:** `ScrollingModelImpl.stickyPanelAdjust` keeps the caret clear of the sticky lines as they are before the scroll. At the new
  place there may be more, which cover it, or fewer, which leave a gap.
- **Jolt:** `crates/jolt-editor/src/editor/scrolling.rs`.
- **Fork:** take the height that they will have there.

### The Sticky Lines page accepts any number without a sign

- **IntelliJ:** the page doesn't register its validators, so a number that isn't between 1 and 20 isn't outlined in red. It is left
  out at OK (`StickyLinesConfigurable.kt` in the `configurable` folder beside it).
- **Jolt:** `crates/jolt-settings/src/pages/sticky_lines.rs`.
- **Fork:** outline it, as the other pages do.

### Breadcrumbs miss the first move after a press

- **IntelliJ:** pressing a crumb keeps the crumbs as they are while the caret goes to its name (`myUserCaretChange` in
  `BreadcrumbsPanel`). Releasing the button asks for the same place again, which moves nothing, so the flag stays and swallows the
  caret's next move: the crumbs are wrong until the one after.
- **Jolt:** the same (`BreadcrumbsPanel::select` in `jolt-editor/src/breadcrumbs_panel.rs`).
- **Fork:** follow the caret from its first move on.

### Applying the Breadcrumbs page fixes every language's default

- **IntelliJ:** `BreadcrumbsConfigurable` stores all languages' check boxes. Those that follow the navigation bar until then (Java's,
  `isShownByDefault`) no longer do, also if only the place of the bar was changed.
- **Jolt:** the same (`pages/breadcrumbs.rs` in `jolt-settings`).
- **Fork:** store only what was changed.

### The name of a YAML key in a list of lists

- **IntelliJ:** `YAMLUtil.getConfigFullName` gives only the innermost index, `a[1].b` for a value of `a[0][1]`.
- **Jolt:** the same (`yaml_name` in `jolt-syntax/src/crumbs.rs`).
- **Fork:** give all of them.

### Scrollbar fades can miss their final frame

- **Community** computes the frame from elapsed milliseconds in
  `platform/platform-api/src/com/intellij/util/ui/Animator.kt` (`onTick`).
  A tick beyond the cycle goes straight to `paintCycleEnd`. The regular thumb
  animator in `platform/platform-impl/src/com/intellij/util/ui/ButtonlessScrollBarUI.java`
  leaves that callback empty, so a delayed paint can leave the thumb brighter.
- **Jolt** follows this in `jolt_ui::animator::Animator::frame` and
  `jolt_editor::error_stripe::ErrorStripe::restart_regular_animator`.
- **Fork** could explicitly set the resting color at cycle end so the final
  appearance is independent of rendering load.

### A vertical tab scrollbar still uses a bottom inset

- **Community** installs the same thin scrollbar for all tab placements in
  `platform/platform-api/src/com/intellij/ui/components/TabsScrollBar.kt`.
  On macOS, `TabMacScrollBarUI.getInsets` in the same directory applies a
  two-pixel bottom inset to the resting thumb even when the strip is vertical.
  On a side strip the thumb gets shorter and keeps its full width.
- **Jolt** reproduces the bottom inset in `jolt_ui::scrollbar::Scrollbar::render`
  for the tab scrollbar.
- **Fork** could inset the edge next to the editor so the vertical thumb
  widens on hover just as the horizontal thumb grows taller.

### Drag previews stay inside the window on Wayland

- **Community** uses a separate drag dialog on most desktops. On Wayland,
  `DockManagerImpl` in `platform/platform-impl/src/com/intellij/ui/docking/impl/DockManagerImpl.kt`
  selects `GlassPaneDragImageView` so the preview is confined to the source window.
- **Jolt** uses `jolt_ui::drag_image::DragWindow` on macOS, Windows and X11.
  The Wayland fallback keeps the label at the nearest visible edge. GPUI's
  Wayland file drag currently passes no icon surface to the compositor.
- **Fork** could supply a compositor-managed drag icon when GPUI exposes
  an internal drag session with a custom Wayland icon and cancellation events.

### The longest edge of an editor drag image can lose a pixel

- **Community** computes a double-precision scale in `DockManagerImpl.MyDragSession`
  in `platform/platform-impl/src/com/intellij/ui/docking/impl/DockManagerImpl.kt`.
  It multiplies each dimension by the scale and truncates. For a 1,200-point
  edge, the product is just below 220 and the image ends up 219 points wide.
- **Jolt** preserves that calculation in `jolt_workbench::editor_area::groups::thumbnail_size`.
- **Fork** could set the longer edge to the intended size directly and round
  only the shorter edge.

### A tab scrolled to at the end is cut off

- **IntelliJ:** `ScrollableSingleRowLayout.doScrollToSelectedTab` leaves out the 3 pixels before the first tab, so a tab
  selected beyond the end of the row stops 3 pixels too early, with its end faded.
- **Jolt:** `SingleRow::scrolled_to` in `crates/jolt-ui/src/jb_tabs/layout.rs`.
- **Fork:** count them, so that the selected tab shows whole.

### A row of tabs that gets wider leaves a gap at its end

- **IntelliJ:** `ScrollableSingleRowLayout.clampScrollOffsetToBounds` counts what is beside the buttons twice. The scroll bar's
  model corrects that, but only by the extent of the layout before, so a row scrolled to its end keeps 13 free pixels there
  after its group or the window got wider.
- **Jolt:** `SingleRow::layout_most` and `ScrollModel` in `crates/jolt-ui/src/jb_tabs/layout.rs`.
- **Fork:** limit the row by its own length, and drop the model.

### A dragged tab waits at the others' buttons

- **IntelliJ:** `DragHelper.findLabel` finds no tab where the pointer's end of the dragged one is over a close button, so the two
  don't change places there, though they do a few pixels before and after.
- **Jolt:** `most_overlapping` in `crates/jolt-ui/src/jb_tabs/drag.rs`.
- **Fork:** go by the tabs' places alone.

### Dragging a tab out depends on the direction

- **IntelliJ:** `SingleRowLayoutStrategy.Vertical.isDragOut` looks at the motion across a column where the end of the column is
  meant, and in a row a tab dragged to the right stays in it, while one dragged past its left end leaves it.
- **Jolt:** `Strip::is_drag_out` in `crates/jolt-workbench/src/editor_area/tab_strip.rs`.
- **Fork:** let a tab leave by the same distance on each side.

### The place after the last tab flickers

- **IntelliJ:** the label for a dragged tab can make a full row overflow. The list button that comes then moves the row's end, so
  that a pointer there is alternately after the last tab and beside the row.
- **Jolt:** `Strip::drop_index` in `tab_strip.rs`.
- **Fork:** find the place in the row as it is without that label.

### The backgrounds of tabs that shrink have different widths

- **IntelliJ:** `IslandsTabPainterAdapter.calcTabLabelWidth` ends a tab's background after its content. Where tabs shrink a little, the room
  of the close button goes to the name, and one whose name needs less has a background narrower than the tab.
- **Jolt:** `LabelGeometry::layout` in `crates/jolt-ui/src/jb_tabs/label.rs`.
- **Fork:** draw it over the whole tab.

### Tabs that shrink count an icon that isn't shown

- **IntelliJ:** `CompressibleTabsRow.createTabInsets` takes the gap between icon and name also with "Show file icon" off, so that the tabs
  end up shorter than they need to be.
- **Jolt:** `TabInsets` in `crates/jolt-ui/src/jb_tabs/rows.rs`.
- **Fork:** leave the gap out then.

### The arrow keys on a tab do nothing

- **IntelliJ:** with a screen reader the selected tab of `JBTabsImpl` can have the focus, and Left and Right on it are meant to select
  the tabs beside it (`TabLabel`'s key listener). The listener is only added if the label can have the focus while it is made, which
  only that of a selected tab can, so it never is. Without a screen reader no tab can have the focus.
- **Jolt:** the keys work, on tabs whose owner lets them have the focus (`JbTabsOptions::focusable_tabs`). No tabs in the app do.
- **Fork:** let the tabs of dialogs and tool windows have the focus, with the frame of other components instead of a dotted one.

### The rows below a title may end beyond the edge

- **IntelliJ:** tabs in several rows with a title before them all start after it, but only the first row is broken as if it did
  (`WrapMultiRowLayout`), so the others go on past the edge by up to the title's width. In a single row the title isn't counted in what the
  tabs need, so the last one is cut off without the button that lists the hidden ones.
- **Jolt:** the same (`jb_tabs/rows.rs`, `jb_tabs/layout.rs`). Nothing sets a title there or here.
- **Fork:** count the title in both.

### A tab longer than the first row leaves that empty

- **IntelliJ:** `WrapMultiRowLayout.doSplitToRows` starts a new row before a tab that doesn't fit, also if none is in the row yet.
- **Jolt:** `Rows::split` in `jb_tabs/rows.rs`.
- **Fork:** put at least one tab in each row, and cut it off.

### Only a row of pinned tabs at the top pins a tab dropped at its end

- **IntelliJ:** `DockableEditorTabbedContainer.add` sets `dropInPinnedRow` for tabs above the editor alone. Below it the tab goes first among
  the ones that aren't pinned, in the other row.
- **Jolt:** `DropPlace::in_pinned_row` in `tab_drag.rs`.
- **Fork:** the same for both.

### A pinned tab changes places with another

- **IntelliJ:** `JBTabsImpl.groupPinnedFirst` swaps a pinned tab with the first one that isn't, which lands where the pinned
  one was, often far from its neighbors.
- **Jolt:** `pinned_first` in `jb_tabs/layout.rs`.
- **Fork:** move the pinned tab, and keep the others in their order.

### Unsplitting reverses the other group's tabs

- **IntelliJ:** `EditorWindow.unsplit` adds each tab of the other group right after the selected one, so they come out in
  the opposite order.
- **Jolt:** `"Unsplit"` in `crates/jolt-workbench/src/editor_area/groups.rs`.
- **Fork:** keep their order, and leave them on the side they were on.

### An editor drag label uses the dialog color and loses tab actions

- **Community** creates a temporary tab with the presentation text and icon in
  `platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt`.
  `JBTabsImpl.startDropOver` paints it at preferred size. The transparent parts
  expose the inherited Swing `control` color in `DockManagerImpl.DragImageDialog`.
  Even a selected file gets dimmed text and has no close button or dirty marker.
- **Jolt** reproduces the actionless layout in `editor_area::TabGeometry` and
  the dialog background in `editor_area::groups::DragLabel`.
- **Fork** could use a dedicated theme color for the drag surface and retain
  useful file state such as unsaved changes while still hiding click targets.

### Empty toolbars leave borders on detached editor windows

- **Community** wraps the editor in `DockWindow.setupToolWindowPane` in
  `platform/platform-impl/src/com/intellij/ui/docking/impl/DockWindow.kt`.
  Even without buttons, the left and right toolbars each occupy a line
  through `createBorder` in `ToolWindowLeftToolbar.kt` and
  `ToolWindowRightToolbar.kt` under `platform/platform-impl/src/com/intellij/toolWindow/`.
  The empty north panel also keeps the vertical gap from the center layout.
- **Jolt** preserves these in `editor_area::floating::Satellite::render`.
- **Fork** could let the editor fill the frame when there are no tool buttons
  or header components to separate.

### Message dialog buttons are sized with a hidden mnemonic marker

- **Community** turns an option such as IdeBundle's `&Cancel` into `"\u001BCancel"`
  (`BundleBase.replaceMnemonicAmpersand`) for the action's name. `DialogWrapper.extractMnemonic`
  strips only `_` and `&`, so `AlertDialog.createJButtonForAction` in
  `platform/platform-impl/src/com/intellij/ui/messages/AlertMessagesManager.kt` sizes the button
  with the marker still in its text. `MnemonicHelper` takes the marker out only once the button is
  in a window. On macOS Java measures the marker in CoreText's substitute font (Hiragino Sans,
  4 pixels at 13), so Cancel comes out 90 pixels wide where its text alone gives 86, and the
  dialog grows with it. CommonBundle's `Cancel` has no mnemonic and stays 86.
- **Jolt** reproduces it in `jolt_ui::mnemonic::dialog_button_text`, the measure
  `alert_dialog::button_width` uses, and measures the marker as Java does in
  `text_metrics::java_char_width`.
- **Fork** could measure the text the button shows, so the same button has one width whichever
  bundle its text comes from.

### A failed save is lost on IntelliJ's asynchronous writes

- **Community**'s `FileDocumentManagerImpl` collects save errors and shows them in the Cannot Save
  Files dialog (`handleErrorsOnSave`). With `vfs.async-content-write.enabled` (on by default,
  `AsyncableFileSystemWrapper.kt`), the write runs on a worker after the document counts as saved:
  `SafeFileOutputStream`'s failure (an unwritable folder: "Unable to create a backup file") only
  reaches the internal errors indicator, the file stays unchanged and no dialog shows.
- **Jolt** doesn't reproduce that: it writes as the synchronous path does and shows the dialog
  (`editor_area::file_dialogs::show_save_failures`), keeping the document unsaved.
- **Fork** could keep that, and also report a failed write that happens late.

### A file's change is its stamp, not its content

- **Community** treats a changed timestamp or length as a content change
  (`FileDocumentManagerImpl.needsRefresh`, the refresh's content events), so touching a file with
  unsaved changes in memory asks `ConflictResolverDialog` even when the content is the same.
- **Jolt** does the same in `editor_area::files` (`content_changed`).
- **Fork** could compare the content before asking.

### Unsaved changes survive a crash only in Jolt

- **Community** keeps unsaved documents in memory and relies on saving them: when the frame loses
  focus, when the IDE is idle, before running and on close (`SaveAndSyncHandlerImpl`). A crash
  loses what wasn't saved, Local History aside.
- **Jolt** writes each unsaved document to a recovery journal as it changes and offers it again
  at the next start (`editor_area::storage::Journal`, `EditorArea::recover`); a recovered document
  is saved only explicitly, through the conflict dialog when its file differs. It isn't a port:
  kept for now, to be decided later.
- **Fork** could keep the journal and drop the conflict dialog for a file that didn't change
  since the journal was written.

### Fill Paragraph takes the file's last line break

- **IntelliJ:** for the last paragraph `ParagraphFillHandler.getEndOffset` stops at the file's last line without
  looking at it, so the line break before it goes.
- **Jolt:** `fill_paragraph` in `crates/jolt-editor/src/text_actions.rs`.
- **Fork:** end at the last line with text.

### Extend Selection takes the whole text from the last paragraph

- **IntelliJ:** `NaturalLanguageTextSelectioner.findParagraphRange` compares the missing end of the last paragraph (-1) with
  its start and gives up, so that the paragraph is never selected by itself. `DocCommentSelectioner` starts a one-line doc
  comment's text at the asterisks: `** Adds. `.
- **Jolt:** `paragraph` and `doc_comment_text` in `extend_selection.rs`.
- **Fork:** the last paragraph; the text without asterisks.

### Extend Selection drops short class names with hyphens

- **IntelliJ:** a whole class name such as `a-b` is a step of its own only if it is long enough, and the least length is taken
  from the character after the next one (`HtmlSelectioner.getMinimalTextRangeLength`), so it is one too short.
- **Jolt:** `crates/jolt-editor/src/extend_selection.rs`.
- **Fork:** always the whole name.

### Usages in the project's own folder are under a row without a name

- **IntelliJ:** `DirectoryGroupingRule.getPresentableGroupText` shows a folder by its path from the project's folder, which is
  empty for that itself.
- **Jolt:** `Group::Directory` in `crates/jolt-workbench/src/usage_view/model.rs`.
- **Fork:** the folder's name.

### Hungry Backspace does nothing with the caret at the text's start

- **IntelliJ:** `HungryBackspaceAction` returns if the caret is at the start, also where text after it is selected.
- **Jolt:** `text_action` in `crates/jolt-editor/src/editor/text_actions.rs`.
- **Fork:** delete what is selected.

### Shrink Selection at the end of the file selects nothing

- **IntelliJ:** `UnSelectWordHandler.doAction` looks for the element at the caret, which the end of the file hasn't, while Extend
  Selection takes the one before it.
- **Jolt:** `shrunk` in `crates/jolt-editor/src/extend_selection.rs`.
- **Fork:** go back through what Extend Selection selected.

### Convert Indents counts from where the selection starts

- **IntelliJ:** `ConvertIndentsUtil.processIndents` measures the first line's indentation from the selection's start
  but replaces all of it, so the line moves left. The hint leaves out how many lines changed. Where the selection starts at a
  space further on in the line, the text before it is deleted.
- **Jolt:** `convert_indents` in `crates/jolt-editor/src/text_actions.rs`, but it leaves that text alone.
- **Fork:** measure from the line's start, and say the number.

### A template saved from a selection keeps its lines' indentation

- **IntelliJ:** Save as Live Template… trims the selection as a whole (`SaveAsTemplateAction.suggestTemplateText`), so the first line
  loses its indentation and the others keep theirs; in Python, where nothing indents them anew, the template is broken.
- **Jolt:** the same (`Editor::template_of_selection`).
- **Fork:** take the indentation that all lines share off each of them.

### A dollar sign in a template saved from a selection

- **IntelliJ:** selected code with `$NAME$` in it becomes a variable of the template, as dollar signs aren't doubled.
- **Jolt:** the same.
- **Fork:** write `$$` for each dollar sign that would start a variable.

### An edited line leaves its old text among the bookmarks

- **IntelliJ:** two seconds after a bookmarked line is changed, a grey bookmark for its old text appears beside it, in case that text
  comes back (`LineBookmarkProvider.kt`). Editing a marked line a few times leaves several.
- **Jolt:** the same (`crates/jolt-workbench/src/bookmarks/following.rs`).
- **Fork:** keep one only when the line itself is deleted.

### A bookmark in several lists can't be removed at once

- **IntelliJ:** toggling a line that several lists have asks nothing and leaves it, a TODO in `BookmarksManagerImpl.kt`.
- **Jolt:** the same (`crates/jolt-workbench/src/bookmarks/model.rs`).
- **Fork:** remove it from the list in use, or from all.

### A wrong list name turns the button off for good

- **IntelliJ:** pressing Create or Add with a name that is taken shows the error and disables the button. A right name typed then
  doesn't enable it again (`GroupInputDialog.kt`).
- **Jolt:** the same (`crates/jolt-workbench/src/bookmarks/group_dialogs.rs`).
- **Fork:** check the name as it is typed.

### The Bookmarks window lists text that is gone

- **IntelliJ:** the grey bookmarks that wait for a deleted line's text have rows of their own, and one takes the selection when it
  appears (`LineBookmarkProvider.kt`, `ui/tree/GroupNode.kt`).
- **Jolt:** the same (`crates/jolt-workbench/src/bookmarks/tree.rs`).
- **Fork:** leave them out, or show them apart.

### Stepping to a bookmark expands all before it

- **IntelliJ:** the search for a bookmark's row walks into everything its list holds before it, which `TreeUtil.promiseMakeVisible`
  expands on the way (`ui/GroupBookmarkVisitor.kt`). A folder at the top of a list opens whenever a later row is selected.
- **Jolt:** the same (`BookmarksView::select`).
- **Fork:** expand the row's own parents only.

### Rows collapse when they change places

- **IntelliJ:** sorting a list or moving a file in it collapses the rows that moved: `AsyncTreeModel` takes them out and adds them.
- **Jolt:** the same (`Tree::collapses_moved`), for the Bookmarks tree.
- **Fork:** keep what is expanded by the row, not by its place.

### Enter and Escape close the Bookmarks popup early

- **IntelliJ:** Enter on a list or folder in the ⌘F3 popup expands it and closes the popup, as the listener that closes it is told of
  every Enter. Escape closes it even while its speed search is open, which elsewhere it ends first (`ShowLineBookmarksAction.kt`).
- **Jolt:** the same (`crates/jolt-workbench/src/bookmarks/popups.rs`).
- **Fork:** close it only when it goes somewhere; let Escape end the search first.

### Spaces removed by a save block undoing from another file

- **IntelliJ:** a save that strips spaces at line ends adds a step that Undo passes over in that file only. A change of two files
  (an arrow between the staged and the local text) can be undone from both, but from the other one it then says "Cannot Undo"
  (`UndoRedo.java`, `UndoRedoStacksHolder.java`). Whether it happens depends on when the file was last saved.
- **Jolt:** the same (`obstacles` in `crates/jolt-workbench/src/editor_area/commands.rs`).
- **Fork:** undo the stripping with the change, from either file.

### Lines not shown yet have an estimated width

- **IntelliJ:** a line that wasn't laid out counts as its columns times the width of a bold italic `W`, so in a proportional or wide
  font the sideways scroll range changes as lines come into view (`EditorSizeManager.java`).
- **Jolt:** the same (`crates/jolt-editor/src/editor/line_widths.rs`).
- **Fork:** measure all lines in the background.

### A notification's button keeps the cursor of its link

- **IntelliJ:** the part of a balloon under the mouse takes the cursor of the action near it. A button has none of its own, so it gets
  the hand that a link left on their panel, once the mouse was over that link (`NotificationsManagerImpl.HoverAdapter`).
- **Jolt:** not reproduced: always an arrow over the button (`crates/jolt-ui/src/notification_balloon.rs`).
- **Fork:** nothing to do.

### Closed tabs are forgotten at a restart

- **IntelliJ:** Reopen Closed Tab knows the tabs closed since the start, by split; closing a split drops its own
  (`EditorWindow.kt`).
- **Jolt:** the same (`crates/jolt-workbench/src/editor_area/closed_tabs.rs`).
- **Fork:** keep them with the project, for all splits.

### The hint after reformatting leaves the cleanup out

- **IntelliJ:** if Reformat File only had something to clean up, its hint says "No lines changed: content is already properly
  formatted" (`FileInEditorProcessor.FormattedMessageBuilder`, which `LayoutCodeInfoCollector` tells nothing of the cleanup).
- **Jolt:** the same, in `notice` (`crates/jolt-workbench/src/layout_code.rs`).
- **Fork:** say that the code was cleaned up.

### Reformatting a folder ignores some of its dialog's boxes

- **IntelliJ:** "Include subdirectories" does nothing: subfolders are always taken (`AbstractLayoutCodeProcessor`'s
  `DirectoryTarget` holds the answer, which nothing reads). For a module or the project, "Cleanup code" does nothing (`ReformatCodeAction.reformatModule`),
  nor does Optimize Imports' "Only changes uncommitted to VCS" (`OptimizeImportsAction`).
- **Jolt:** not reproduced: each box does what it says (`crates/jolt-workbench/src/layout_code/{bulk,files_dialogs}.rs`).
- **Fork:** nothing to do.

### A hint above the editor covers the tabs

- **IntelliJ:** the hint with an opening line that is out of view goes over the tabs, the banners or the toolbar above the editor
  (`EditorFragmentHint.show`), and how many lines it has depends on how much of the window is above the editor
  (`getAvailableVisualLinesAboveEditor`). Of a longer declaration it shows the last lines, without its name.
- **Jolt:** the same (`render_fragment` and `lines_above` in `crates/jolt-editor/src/editor/fragment_hint.rs`).
- **Fork:** show it in the editor, as the sticky lines are, and always with the line that has the name.

### Context Info ends in nothing

- **IntelliJ:** each press of Context Info shows the declaration around the one shown before. After the outermost the hint goes, and the next
  press starts from the innermost one again (`ShowContainerInfoHandler`). Declarations that are in view are skipped without a word, so
  that nothing happens where all are.
- **Jolt:** the same (`show_context_info`).
- **Fork:** the breadcrumbs or the sticky lines tell the same at once.

## Commit messages

### A light bulb with nothing behind it

- **IntelliJ:** the caret on a too long subject brings the bulb, though that problem has no fix; ⌥⏎ and a click on the bulb do nothing.
- **Jolt:** the same (`crates/jolt-workbench/src/commit_message.rs`).
- **Fork:** no bulb without something to choose.

### A merge loses the message written before it

- **IntelliJ:** without the staging area, git's message for a merge replaces the one in the field for good. The message before it
  is meant to come back once the merge is over, but the field's listener (`ChangeListCommitMessagePolicy`) has saved git's over it
  by then. With the staging area it does come back (`GitStageCommitMessagePolicy`).
- **Jolt:** the same (`crates/jolt-workbench/src/commit_view/message_policy.rs`).
- **Fork:** bring the message back in both cases, unless git's was edited.

### Cancelling the message history can undo an earlier edit

- **IntelliJ:** closing the list without choosing undoes one step in the field (`ShowMessageHistoryAction.cancelPreview`), whether
  the list changed the message or not. If the first message is the one in the field, as after unticking Amend, that step is the
  edit before.
- **Jolt:** the same (`crates/jolt-workbench/src/message_history.rs`).
- **Fork:** undo only if a preview changed the message.

### A commit leaves its message in the field

- **IntelliJ:** the committed message stays, unless "Clear initial commit message" is on (`AbstractCommitMessagePolicy`), so the
  next commit starts with the last one's text.
- **Jolt:** the same (`MessagePolicy::after_commit`).
- **Fork:** empty the field after a commit; the message is in the history.

## Text fields

### Two word rules in one text field

- **IntelliJ:** a text field's word moves and deletes (Alt+arrows, Alt+Backspace) are the
  editor's actions running on the field (`TextComponentEditorAction`), so they stop where the
  editor's caret stops are (`EditorActionUtil`: identifier runs, other characters one by one),
  while a double click selects by the JDK's word `BreakIterator` (`DefaultCaret.selectWord`),
  which joins letters across `.`, `-`, `'` and `_` and digits across `,` and `.`. In
  `beta.gamma`, Alt+Right stops at the full stop while a double click selects the whole of it.
- **Jolt** keeps both (`jolt_ui::words`: `next_word_end` and `previous_word_start` for the
  actions, `java_word_at` for the double click).
- **Fork** could pick one rule for both, the editor's, which users also meet in editors.

## Tables and lists

### Ignored folders come below the others by their class's name

- **IntelliJ:** a changes tree sorts rows of different classes by the classes' names (`ChangesBrowserNode.BROWSER_NODE_COMPARATOR`).
  In the staging area an ignored folder is a `git4idea…` node and a grouping folder a `com.intellij…` one, so ignored folders come
  after all folders and mixed with the ignored files.
- **Jolt:** the same (`compare_nodes` in `crates/jolt-workbench/src/stage_tree.rs`).
- **Fork:** sort the folders together by name.

### Header edges promise more and less than they do

- **IntelliJ:** a `JTableHeader`'s last edge shows the resize cursor, but nothing is after its column to share the difference, so
  a drag there does nothing. The first column's left edge shows no such cursor, but a double click there fits the column
  (`JBTableHeader.getColumnToPack`). Fitting a column that already is as wide as its widest cell cuts it down to its name
  (`packColumn`), so a second double click undoes the first.
- **Jolt** does the same (`jolt_ui::table_header`).
- **Fork** could leave the resize cursor off the last edge, and always fit a column to its content.

### A moved column takes the keyboard's cell with it

- **IntelliJ:** `DefaultTableColumnModel.moveColumn` ends with a change to the moved column's selection, which puts the lead there.
  The keys then go on from the moved column, not from the cell that was selected.
- **Jolt** does the same (`Table::header_dragged`).
- **Fork** could leave the lead on its cell.

### Tables never scroll sideways

- **IntelliJ:** a `JTable` always is as wide as its view (`getScrollableTracksViewportWidth`, unless `AUTO_RESIZE_OFF`, which only
  the UI inspector's `StripeTable` sets). Many columns in a narrow window are squeezed together, down to 15 pixels each, and a
  column can only be widened at the cost of those after it.
- **Jolt** does the same (`Table::column_widths`, `table_header::resize_subsequent`).
- **Fork** could give each column a least width that keeps it readable, and scroll sideways once they no longer fit.

### A disabled tree looks like any other

- **IntelliJ:** nothing in a tree's painting asks whether it is enabled: `ColoredTreeCellRenderer` never disables itself, and
  `CheckboxTreeCellRendererBase` disables a box for its node only. With Enable postfix completion off, the tree of templates looks
  as it did, though the fields above it turn grey. A click on a box even still changes it (`CheckboxTreeHelper.setupMouseListener`
  asks only the node).
- **Jolt** draws it the same (`Tree::set_enabled`), but a disabled tree takes no clicks and no keys.
- **Fork** could draw the texts and boxes of a disabled tree in the disabled colors, as a disabled table's.

### The badge of a disabled tab can't be read

- **IntelliJ:** a disabled label shows its icon through a gray filter (`UIUtil.getGrayFilter`), a `Badge` too. "New" becomes a gray
  pill with nothing in it to see, and "Beta" is hardly there, though badges have a disabled look of their own (`Badge.enabled`).
- **Jolt** draws the same (`Badge::grayed`), in a disabled `TabbedPane`.
- **Fork** could draw a disabled component's badges in their disabled colors.

### A press in a row chooses its field only once

- **IntelliJ:** a press on a row that opens into an editor gives the focus to the field that is at that place. But once a field had
  the focus, the same one gets it in every other row, wherever the press is (`JBListTable.myLastFocusedEditorComponentIdx`).
- **Jolt** does the same (`RowTable::edit`).
- **Fork** could let a press always choose, and keep the remembered field for the keys.

### Escape on an empty row closes the dialog too

- **IntelliJ:** Escape removes a selected empty row (`JBListTable.isRowEmpty`). When the row isn't edited, the key goes on and closes
  the dialog as well.
- **Jolt** does the same (`RowTable::takes`).
- **Fork** could stop at removing the row.

### A cell's list can't be used by keyboard

- **IntelliJ:** F2 or Space opens the list of a cell with a `ComboBoxTableRenderer`, but the table keeps the focus: an arrow closes the
  list and goes to the next row, Enter closes it without choosing. The cell itself goes blank once the rows are painted again, as the
  table uses one component to draw the column and to edit in it, and then another press on the cell opens the list again instead of
  closing it.
- **Jolt** leaves the keys to the table too (`EditableTable`), but the cell keeps its text and another press always closes the list.
- **Fork** could let the arrows and Enter choose from the list.

### A message over a cell moves by two pixels

- **IntelliJ:** the message over a cell with an error is placed above the text, inside the cell's border. When the mouse goes on to
  another cell with the same message, the popup only moves, and that place leaves the border out (`CellTooltipManager`): it is 2
  pixels higher there.
- **Jolt** does the same (`ValidationTooltip::over_cell`).
- **Fork** could place it the same way each time.

### A disabled table's check boxes stay blue

- **IntelliJ:** a disabled `JBTable` turns its texts and its header grey (`getForeground`), but not its check boxes:
  `BooleanTableCellRenderer` asks whether the cell can be edited, which the model answers without looking at the table. Tables
  that are meant to be disabled see to it themselves: `MultiStateElementsChooser`, `EnvironmentVariablesDialog`,
  `OptionTableWithPreviewPanel`.
- **Jolt** does the same in `EditableTable`. None of its tables with check boxes is ever disabled yet, except in the gallery.
- **Fork** could draw the boxes of every disabled table as disabled ones.

### A check box's cell has another border on macOS

- **IntelliJ:** the theme names one border for all cells with the focus. On macOS Java's own look and feel replaces it for check boxes
  (`JTable.BooleanRenderer`) as soon as a window with a table gains or loses the focus: a light blue line, two points wide, that is as
  light in dark themes. It is the system's color for cells, so it changes with the accent color.
- **Jolt** does the same (`box_focus_frame` in `crates/jolt-ui/src/editable_table/cells.rs`), with the blue of the default accent color.
- **Fork** could draw the theme's border everywhere.

### The name over the check boxes is cut off

- **IntelliJ:** `OrderPanel` makes the column with the check boxes as wide as its name between two blanks and 4 points. The header's
  insets need more, so "Export" shows as "Exp…".
- **Jolt** does the same (`crates/jolt-ui/src/order_panel.rs`). `OrderPanel` can also leave out its check boxes, and then fails with an
  exception; Jolt's has no such option.
- **Fork** should make the column wide enough for its name.

### A row dragged back keeps the last row's line

- **IntelliJ:** while a table's row is dragged, a line shows at the row it would change places with. Back over its own row nothing
  tells the line to go (`RowsDnDSupport`), so it stays at the last row, though a drop there does nothing.
- **Jolt** does the same (`row_dragging::dragged_over`).
- **Fork** could hide the line over the row itself.

### The frame of a toggle's icon is at the item's corner

- **IntelliJ:** a toggle with an icon that is on has a frame around the icon in a menu (`PoppedIcon`). The frame is painted from the corner
  of the whole item, larger by the icon's distance from it, so it covers the item's start and the first letters of its text, and is cut off
  below. A disabled item's icon is painted as a picture of its own, where the frame fits. In macOS's menu bar, which has no icons, such a
  toggle doesn't show whether it is on.
- **Jolt:** the same frame (`popup_menu::toggle_frame`), but a check mark in macOS's menu bar.
- **Fork:** frame the icon alone, or show a check mark for every toggle.

### The line between rows is a pixel low

- **IntelliJ:** for rows that are dropped above and below others, `RowsDnDSupport` moves the line of 2 pixels by `cellBounds.y -= -1`, which
  is down, where one pixel up would put it over the edge between the rows.
- **Jolt** does the same (`row_dragging::LINE_SHIFT`). The Bookmarks tree has its line over the edge, as in IntelliJ.
- **Fork** could put it over the edge everywhere.

### Dragged rows change places instead of moving between others

- **IntelliJ:** a row dropped on another one is exchanged with it (`EditableModel.exchangeRows`), so dragging the first of five rows
  to the end puts the last one first. The line above or below the row looks like a place between two rows.
- **Jolt** does the same (`TableEvent::RowsExchanged`).
- **Fork** could move the row to where the line is, and leave the others in their order.

### Small combo box buttons look flat

- **IntelliJ:** a `ComboBoxAction`'s small button, such as the severity on the Commit page of the settings, has a background of its own
  (`ComboBoxButton.background`), but the Islands themes give it the panel's color. It looks the same under the mouse, pressed, and
  while its list shows (`DarculaButtonUI.getBackground` asks for none of these).
- **Jolt** does the same (`ComboBoxButton`).
- **Fork** could draw it as the combo boxes beside it, with a hovered and a pressed look.

### Columns come back as they were

- **IntelliJ:** most tables forget the order and widths that their columns were given once the dialog closes.
- **Jolt** does the same.
- **Fork** could keep them for each table, as the Git log does.

### A row's button leaves room for a scroll bar that is wider than the bar

- **IntelliJ:** `HoverChangesTree` keeps the button at the end of a row clear of the overlay scroll bar by `UIManager`'s
  `ScrollBar.width`, 16, though the bar it draws is 14 wide.
- **Jolt** keeps the same 16 (`jolt_ui::tree`, `hover_icon_width`).
- **Fork** could use the bar's own width.

### Page moves and arrow moves start from different rows

- **IntelliJ:** `ScrollingUtil._move` (Up, Down) steps from the selection's lead, while
  `movePageUp` and `movePageDown` step from its first selected row and then call
  `ensureIndexIsVisible(index, 0)`, which scrolls the selected row toward the middle of the view
  after the page scroll put it at the top or bottom. A page move after Shift-extending upward
  jumps from the top of the selection, not from where the user was, and the view settles at a
  position neither page-aligned nor centered.
- **Jolt** reproduces both in `jolt_ui::list_selection` (`move_by`, `move_page_up`,
  `move_page_down`), with `JBViewport.scrollRectToVisible`'s cutting of the rectangle to the
  viewport's height.
- **Fork** could page from the lead, keep the moved-to row where the page put it, and select a
  range when paging with Shift from the same anchor rule as the arrows.

### Left and Right are registered twice on the log table

- **IntelliJ:** `ScrollingUtil.installActions` registers Left and Right on every table to move to
  its first and last rows, and the log's keymap actions Go to Child and Go to Parent take the
  same keys; the keymap wins, so the table's registration never runs there, while plain tables
  jump to their ends on an arrow that elsewhere moves sideways.
- **Jolt** binds the log's keymap actions in a key context nested inside `ScrollingUtil`'s, so they
  win the same way (`commit_table::TABLE_ACTIONS`).
- **Fork** could drop Left and Right from `ScrollingUtil` and keep Home and End for the ends.

### An empty list that can be filtered says that nothing matches

- **IntelliJ:** a list that typing filters says "No matches found" whenever it is empty, although nothing is typed and its owner gave it
  another text (`ListWithFilter`'s constructor replaces it). In lists side by side (`FinderRecursivePanel`) an empty folder says so
  instead of "No entries", and so does each list for a moment before its items are there.
- **Jolt:** `ListFilter` and `JbList::with_filter` do the same.
- **Fork:** the owner's text while nothing is typed, and none while the items are worked out.

### A right click in a list acts on another item than the one under the mouse

- **IntelliJ:** a right click neither selects the row under the mouse nor gives the list the focus (`BasicListUI`), unlike in trees and
  tables. The menu of lists side by side (`FinderRecursivePanel`) is for the item chosen before, wherever the click was.
- **Jolt:** `JbList::set_popup_menu` and `FinderPanel` do the same.
- **Fork:** select the row under the mouse first, as trees do.

### Lists as wide as an empty text they don't show

- **IntelliJ:** `JBList.getPreferredSize` is at least as wide as the list's empty text ("Nothing to
  show") even when the list has items, so a list popup with short items, such as the Branch
  filter's Local step, is wider than its rows need, with room on the right.
- **Jolt** sizes `jolt_ui::list_popup::ListPopup` the same way (`status_text::NOTHING_TO_SHOW`).
- **Fork** could count the empty text only while the list is empty.

### The Find in Files mask combo box counts a hidden child

- **IntelliJ:** `FindPopupHeader.createFileFilter` sums its children's preferred widths, the combo
  box UI's hidden `CellRendererPane` included, whose AWT peer answers 1 by 1.
- **Jolt:** `find_files`'s `CELL_RENDERER_PANE_WIDTH`.
- **Fork:** size it from the text and the button alone.

### Find in Files' results never show hints

- **IntelliJ:** `TableExpandableItemsHandler.isEnabled` holds only for a table straight in a
  `JViewport` (`BasicTableUI` repaints rows badly otherwise). `FindPopupPanel` wraps its results
  table in `scrollContent` with the load-more row, so a cut-off usage never expands on hover.
- **Jolt:** `find_files::results_table` turns the table's hints off.
- **Fork:** show the hint, as every other table does.

### Two edges between the same commits swap places from run to run

- **IntelliJ:** a filtered log keeps a shown edge and adds a dotted one between the same two commits
  when they are also joined through hidden ones (`CollapsedGraph`, `DottedFilterEdgesGenerator`).
  `GraphElementComparatorByLayoutIndex` puts each of the two before the other, and the rows' edges
  come from a `HashSet` whose `GraphEdge.hashCode` takes the edge type's identity hash, so which
  of them `TimSort` puts left (and the columns of everything after) changes between runs of the IDE.
- **Jolt** follows Java's sort steps for rows of fewer than 32 elements (`log_graph::java_sort`) and
  feeds them the shown edge first, the order the reference showed when checked.
- **Fork** could draw the dotted edge only where no shown one joins the same commits, or order the
  two by type.

### What the mouse highlighted in the log's graph stays so

- **IntelliJ:** only a move over the table sets what is highlighted (`GraphCommitCellController.performMouseMove`), so an arrow or
  a stretch of the graph stays highlighted once the mouse has left the table from there.
- **Jolt:** `CommitTable::graph_mouse_move`.
- **Fork:** take the highlight away as the mouse leaves.

### Collapsing all branches forgets the selected commit

- **IntelliJ:** Collapse and Expand Linear Branches hand no earlier selection to `GraphCommitCellController.handleGraphAnswer`, so
  that nothing is selected afterwards, even if the commit still shows. A click on the graph keeps the selection.
- **Jolt:** the same (`GitLogView::show_collapsed`).
- **Fork:** keep the selected commits that still show.

### The graph's recommended width rounds from NaN

- **IntelliJ:** `PrintElementGeneratorImpl.calculateRecommendedWidth` adds the weighted standard
  deviation, `sqrt(sumSquares - average²)`, to the average width. For a graph whose rows are all
  as wide (a linear history), rounding leaves `sumSquares` a hair below `average²`, the square
  root is NaN and `Math.round` turns the width into 0; the subjects then start after each row's
  own graph only.
- **Jolt** computes it the same way (`log_graph::recommended_width`) and keeps the NaN's 0.
- **Fork** could clamp the variance at 0, or lay the subjects out by the widest row in view.

### A dialog saved below its minimum size reopens much larger on macOS

- **IntelliJ:** Find in Files shrunk to its smallest (309 tall) reopens as Replace in Files at 630, not
  at Replace's minimum. `FindPopupPanel.showUI` first makes the window twice its preferred height.
  While it shows, `DialogWrapperPeerImpl`'s `MacDirtySizeHack` has `getSize` return the saved size, but
  `getHeight` still returns the window's. `Window.setMinimumSize` finds the first too small and
  grows from the second, which replaces the saved size.
- **Jolt:** `find_files::show` opens such a window at `showUI`'s size on macOS.
- **Fork:** open it at its minimum size.

### Clicking the main window hides a modal alert

- **IntelliJ:** on macOS, a click on the frame an alert blocks brings the frame above the alert, which
  keeps the focus but may be covered entirely.
- **Jolt** does the same.
- **Fork:** bring the alert back to the front.

### A line split between two pages of results loses marks

- **IntelliJ:** Find in Files' rows never change once shown (`FindPopupResultsAutoloadHandler`'s frozen
  rows). When a page ends within a line, that line's later matches are counted but not marked, in
  the row or in the preview.
- **Jolt** does the same (`FindFiles::finish_pass`).
- **Fork:** end a page at the end of a line, or add the later matches to the row.

### The Copy popup runs several paths together

- **IntelliJ:** with several files selected, `CopyReferencePopup` shows the text it would copy in a
  label, which leaves the line breaks out: `same.txtsame.txt`. The copied text is right.
- **Jolt** does the same (`context_menus::copy_row`).
- **Fork:** separate the paths with a comma, or show the first and a count.

### An icon moves when it gets a badge

- **IntelliJ:** `HoledIcon` grows by what its dot reaches past the icon (16 to 18 pixels), and a button
  centers the larger icon: the filter icon moves a pixel left and down when a filter is on.
- **Jolt** does the same (`jolt_ui::icon`'s `Badge::combined_bounds`).
- **Fork:** keep the icon in place and let the dot reach past it.

### A hint moved to the other side of its line shifts the wrong way

- **IntelliJ:** `BalloonImpl.Above.getChangeShift` answers minus the line height for a balloon that was
  to go below, and `getShiftedPoint` subtracts it, so the pointer ends a line further down instead of
  up. `Below` mirrors it correctly.
- **Jolt:** `balloon::place` (`position_change_shift`).
- **Fork:** move the target to the line's other edge.

### Search fields keep room for scroll bars that take none

- **IntelliJ:** `JBScrollPane.Layout.preferredLayoutSize` adds a needed bar's thickness even when the bar lies
  over the content (macOS's overlay style), so a search field with a long line has 14 empty pixels below its
  text, and one with more than three lines 14 at its right.
- **Jolt:** `jolt_ui::search_text_area::Rows`.
- **Fork:** add the room only for bars that take it.

### Empty matches are counted twice and can't be stepped over

- **IntelliJ:** `SearchResults.findInRange` finds an empty match again when it goes on from the match's end, so
  `^` in 207 lines says 413 results. Next (`firstOccurrenceAfterCaret`) looks from the caret on, where the
  current empty match still is, so it never moves.
- **Jolt:** `Search::find_within` and `Editor::search_move`; replacing takes each once, as IntelliJ does.
- **Fork:** count each once and step past the current one.

### Exactly 10,000 matches are neither highlighted nor explained

- **IntelliJ:** `LivePreview.isBelowMatchesLimit` highlights fewer matches than the limit, while the "Click to
  highlight" link shows for more than it.
- **Jolt:** `Editor::highlighted_search` and `Editor::too_many_matches`.
- **Fork:** use one comparison for both.

### History lists cut their texts off

- **IntelliJ:** `SearchTextArea.ShowHistoryAction` fixes the list's width before the popup gives it its
  own wider renderer, so even a list with room to grow cuts its longest text off, without an ellipsis.
  An emptied query also joins the history, as a blank row, and an empty list says "No matches found"
  (`ListWithFilter`).
- **Jolt:** `FindHistory::show` in `crates/jolt-editor/src/search_bar.rs`.
- **Fork:** size the list to its texts, end cut ones with an ellipsis, and leave blank ones out.

### An error that replaces another keeps the first one's popup and outline

- **IntelliJ:** `ComponentValidator.updateInfo` only resets for another message when its height differs.
  When a File mask error turns into a Directory one, the popup stays over the mask with the new text,
  and the mask's outline stays red.
- **Jolt:** not reproduced: the popup and the outline move to the new error's field
  (`crates/jolt-workbench/src/find_files/validation.rs`).
- **Fork:** nothing to do.

### The find bar's icons overlap when it is narrow

- **IntelliJ:** `SearchTextArea` lays its icons out from the right whatever the field's width, so in a
  narrow editor they run over the history button and the text has no room.
- **Jolt:** `SearchTextArea` in `crates/jolt-ui/src/search_text_area.rs` does the same.
- **Fork:** keep a least width for the text, and move the options into the More popup.

### Groups in the Find tool window have no preview

- **IntelliJ:** `UsageViewImpl.updateOnSelectionChanged` previews only the lead result. A file or
  folder shows "Select item to preview", and several selected results show one of them.
- **Jolt:** `update_preview` in `crates/jolt-workbench/src/usage_view.rs` does the same.
- **Fork:** highlight all of a file's results when the file, or several of them, are selected, as the
  Find in Files popup does.

### Replace All stays enabled with every result excluded

- **IntelliJ:** `ReplaceInProjectManager.addReplaceActions` enables Replace All while there is any
  result, and then does nothing if all are excluded.
- **Jolt:** `buttons` in `crates/jolt-workbench/src/usage_view.rs` does the same.
- **Fork:** disable it.

### Search Everywhere's "Local Changes" heading is one scope too high

- **IntelliJ:** `ScopeChooserAction.collectScopesAndSeparators` stores a separator under the scope
  before it, and `getSeparatorAbove` then draws it above that scope. So "Module" is listed under
  Local Changes.
- **Jolt:** `choose_scope` in `crates/jolt-workbench/src/search_everywhere.rs` does the same.
- **Fork:** put the heading above All Changed Files.

### Search Everywhere forgets the newest search when its history is full

- **IntelliJ:** `SearchHistoryList` keeps 50 texts per tab, and with the newest first it removes the
  first one, which is the text just saved.
- **Jolt:** `crates/jolt-workbench/src/search_everywhere/history.rs` removes the oldest instead. This
  is not reproduced.
- **Fork:** nothing to do.

### Search Everywhere's Actions tab says nothing when nothing matches

- **IntelliJ:** `SeEmptyResultInfoProvider.getEmptyResultInfo` says "Nothing found." only on All and
  Text. On Actions with the disabled ones included it has nothing to offer, so the list stays blank.
- **Jolt:** `empty_lines` in `crates/jolt-workbench/src/search_everywhere.rs` does the same.
- **Fork:** say "Nothing found." on every tab.

### Escape in the pattern field closes Settings

- **IntelliJ:** `IgnoredFilesAndFoldersPanel`'s field cancels the edit at Escape, but the dialog's
  own action (`DialogWrapperPeerImpl`, `ACTION_EDITOR_ESCAPE` on the root pane) takes the key first,
  so the dialog closes and the other changes on its pages are lost.
- **Jolt:** `field_action` in `crates/jolt-settings/src/patterns_panel.rs` does the same.
- **Fork:** cancel the edit only.

### An invalid pattern shows only at Enter, and moves the list by a pixel

- **IntelliJ:** `PatternEditField` means to turn red while an invalid pattern is typed, but
  `parseValue` throws before the listener runs. The red border is a pixel taller, and a text field is
  its own validate root, so the height follows only when a balloon comes or goes. The same race can
  leave the field without a height for a moment when it opens; Jolt doesn't reproduce that.
- **Jolt:** `Editing.tall` in `crates/jolt-settings/src/patterns_panel.rs`.
- **Fork:** turn red while typing, and give both borders the same height.

### Search Everywhere's preview of a file opens at its end, all of it highlighted

- **IntelliJ:** a file without a structure view is a usage of its whole text
  (`SearchEverywherePreviewFetcher`), so `UsagePreviewPanel.highlight` colors every line and centers
  on the caret, which goes to the usage's end.
- **Jolt:** `WHOLE_FILE` in `crates/jolt-workbench/src/usage_preview.rs`.
- **Fork:** show the file's start, or where its editor was last, with nothing highlighted.

### Search Everywhere's Filter can't be used from the keyboard

- **IntelliJ:** `ShowFilterAction.showPopup` makes the popup unfocusable, so the chooser's keys (Space,
  Home, speed search) never work in it. Its buttons are in a `FlowLayout` in a row of fixed height:
  narrower than 254, Invert wraps to a second row that is cut off.
- **Jolt:** `FilterPopup` in `crates/jolt-workbench/src/search_everywhere/filter.rs`.
- **Fork:** let the popup take the focus, and make the row as tall as its buttons need.

### Two menus don't highlight their items on macOS

- **IntelliJ:** `ShortcutTextField.showPopup` (the Keyboard Shortcut dialog) and `DarculaTabbedPaneUI.ShowHiddenTabsButton` (the tabs
  that a tabbed pane has no room for) add plain items to a `JBPopupMenu`, which get the look and feel's own UI instead of
  IntelliJ's: lower rows, another indent, and on macOS (`AquaMenuItemUI`) nothing that shows which item the mouse or the arrow keys
  are on. On Windows and Linux (`BasicMenuItemUI`) the whole row is highlighted, without the rounding of other menus.
- **Jolt:** `ItemLook::Aqua` and `ItemLook::Basic` in `crates/jolt-ui/src/popup_menu.rs`.
- **Fork:** give them the look of every other menu.

### Conflicting shortcuts are listed in no useful order

- **IntelliJ:** `KeymapImpl.getConflicts` collects them in a `HashMap`, so the dialog lists them by hash.
- **Jolt:** `ActionSystem::conflicts` and `sort_as_hash_map` in `crates/jolt-actions/src`. The order can
  still differ where IntelliJ has more actions, as its table is then larger.
- **Fork:** list them by name, or the ones that work in the same place first.

### The Keyboard Shortcut dialog never shrinks back

- **IntelliJ:** a dialog grows to its new minimum size (`DialogRootPane.validate`) when the conflicts
  appear, and keeps it, with an empty space, when they go. Only the ones it opens with widen it.
- **Jolt:** `Follow::Minimum` in `crates/jolt-ui/src/dialog.rs`.
- **Fork:** follow the preferred size, or always keep room for the conflicts.

### The Find window's filters do nothing for text results

- **IntelliJ:** `UsageViewImpl.addFilteringFromExtensionPoints` adds the read, write, generated code and
  comments filters to Search Everywhere's results, though its text and file results are never of those
  kinds, so the buttons change nothing.
- **Jolt:** `crates/jolt-workbench/src/usage_view/filters.rs`.
- **Fork:** let the comments filter hide the results found in comments, and leave the others out.

### Collapsed keymap groups expand again after a filter

- **IntelliJ:** `TreeExpansionMonitor` remembers expanded nodes by instance. Every rebuild of the keymap
  tree makes new nodes, so collapsing a group forgets only what was expanded since the last rebuild,
  and clearing a filter expands the group again.
- **Jolt:** `ExpansionMonitor` in `crates/jolt-settings/src/pages/keymap.rs`.
- **Fork:** remember the groups by their paths.

### macOS shortcuts with Fn count as conflicts without it

- **IntelliJ:** the system's shortcuts lose their Fn key, so Fn⌃F (Fill, in macOS's window tiling)
  conflicts with every action on ⌃F, though both work. ⌃←, ⌃→, ⌃↑ and ⌃↓ are named after tiling, not
  Mission Control and the spaces, which really take them. `SystemShortcuts.readSystem` also has the
  names for ⇧⌘[ and ⇧⌘] the wrong way round.
- **Jolt:** `crates/jolt-settings/src/system_shortcuts.rs` (`stroke`, `HOT_KEYS`, `TAB_WINDOWS`).
- **Fork:** leave out letters with Fn, prefer the shortcuts without it, and swap the two names.

### The conflicts panel names three conflicts at random and is cut off

- **IntelliJ:** `KeymapPanelUi.fillConflictsPanel` names the first three of a `HashMap`, by the hashes
  of the system shortcuts' ids, each by the first action registered with it, often one that is never
  used. The text doesn't wrap, so a narrow page cuts it off.
- **Jolt:** `SystemShortcuts::conflicts`, `render_conflicts` in `crates/jolt-settings/src/pages/keymap.rs`.
- **Fork:** name the most used actions first, and wrap the text.

### A folder's tooltip goes by the average character

- **IntelliJ:** the trust question's `TooltipMouseAdapter` finds the character under the mouse as if
  all were as wide, in the plain font, though the name is bold, so the area is off by some pixels.
- **Jolt:** `tooltip_range` in `crates/jolt-workbench/src/trusted_projects.rs`.
- **Fork:** use the name's real bounds.

### A background task's shortened text loses its start

- **IntelliJ:** when the task is too long for the status bar, `InlineProgressPanel.doLayout` gives it
  the panel's whole width but still leaves room for the count, so the first letters are cut off as
  well as the end.
- **Jolt:** `shape` in `crates/jolt-workbench/src/progress_panel.rs`.
- **Fork:** take the count's room off the text's width.

### Tab stops at cancel buttons that aren't there

- **IntelliJ:** the Processes popup's focus order has the button of every task, also of those that
  can't be cancelled, whose button isn't painted.
- **Jolt:** `ProcessPopup::key_down` in `crates/jolt-workbench/src/process_popup.rs`.
- **Fork:** skip them.

### Long problem messages make a very wide popup

- **IntelliJ:** a problem's popup grows to 950 px before its text wraps
  (`CombinedPopupLayout.MAX_POPUP_WIDTH`), while the documentation under it asks for 500 at most
  (`DocumentationHtmlUtil.docPopupPreferredMaxWidth`).
- **Jolt:** already changed: messages wrap at 500, `MAX_WIDTH` in
  `crates/jolt-ui/src/highlight_hover_popup.rs`.
- **Fork:** keep it.

### The compiler's problems and suggestions are at outdated places

- **IntelliJ:** takes every place a server sends for one in the current text (`LspPublishDiagnosticsCache`,
  `LspIntentionAction`). rust-analyzer passes on what `cargo check` said about the saved files, also
  after unsaved edits and labelled with the current version. So underlines jump to old lines, and a
  suggestion can be offered at another problem and change the text there.
- **Jolt:** already changed: a plugin names the sources of such problems (`saved-text-sources`), and
  `checked_text.rs` in `jolt-lsp` moves them and their suggestions along with the edits since.
- **Fork:** keep it.

### Context actions are sorted by name

- **IntelliJ:** sorts each group of actions by name (`DefaultIntentionsOrderProvider`), which loses the
  server's order, the most likely import first.
- **Jolt:** already changed: the server's order, `entries` in
  `crates/jolt-workbench/src/editor_area/context_actions.rs`.
- **Fork:** keep it.

### Documentation that starts with an empty line has no definition

- **IntelliJ:** takes a code block at the very start of a server's answer for the definition and shows
  it without a box over a line (`LspDocumentationData.parseLeadingCodeFence`). rust-analyzer's answers
  start with an empty line, so its module path and signature are two boxes in the description.
- **Jolt:** already changed for servers whose plugin says so (`documentation-has-path`): the signature is
  the definition, with the path small and gray over it (`Documentation::split_path` in
  `crates/jolt-lsp/src/documentation.rs`). Other servers' answers are read as in IntelliJ.
- **Fork:** keep it.

### Documentation's lengths are 1.3 times what its style says

- **IntelliJ:** Swing takes a CSS `px` for 1.3 pixels, so 4 is 5 and 10 is 13, while text sizes and
  lengths without a unit stay; the ⋮ button covers the text under it.
- **Jolt:** `css` in `crates/jolt-ui/src/documentation_pane.rs`.
- **Fork:** plain lengths, and room for the button.

### Documentation follows the interface's font in steps

- **IntelliJ:** documentation's text is the size chosen for it times the interface font's by 13, rounded to a quarter
  (`JBUIScale.discreteScale`): with the interface at 14 it stays at 13, at 15 it is 16, at 18 it is 20. Its gaps and icons
  follow only the size chosen for it.
- **Jolt:** `DocumentationFontSize::scaled` in `crates/jolt-ui/src/documentation_font_size.rs`.
- **Fork:** the interface font's size exactly, and the gaps with it.

### Completion heeds the first letter's case

- **IntelliJ:** "string" doesn't suggest `String` unless "Match case" is off
  (`CodeInsightSettings.COMPLETION_CASE_SENSITIVE`, `FIRST_LETTER`).
- **Jolt:** `CompletionSettings::case` in `crates/jolt-editor/src/settings.rs`.
- **Fork:** match in any case, and put the names in the typed case first.

### Completion's rows don't show the pointer

- **IntelliJ:** a row of the completion popup looks the same under the pointer, though a click selects it and a double click inserts
  it: `LookupImpl`'s list has no `ListHoverListener`, and `LookupCellRenderer` colors only the selected row. In a list popup the
  row under the pointer is selected (`ListPopupImpl.MyMouseMotionListener`), and other lists have a color for it
  (`List.hoverBackground`).
- **Jolt** does the same (`LookupView::render_row`).
- **Fork** could draw the row under the pointer in `List.hoverBackground`. Selecting it would be wrong: the pointer often rests where
  the popup opens, and Enter would then insert something else.

### Completion hides an item's documentation

- **IntelliJ:** documentation beside the list is off by default (`AUTO_POPUP_JAVADOC_INFO`); F1 shows it.
- **Jolt:** `CompletionSettings::documentation`.
- **Fork:** on by default, as in most editors.

### The list of suggestions counts its insets twice

- **IntelliJ:** an item's width has the row's borders, the labels' and a bold "W" added
  (`LookupCellRenderer.calculateWidth`), then the text's indent once more (`LookupUi`), and its trimming
  ignores the row's own insets, so the list is wider than its widest item.
- **Jolt:** `Style::item_width` and `LookupView::bounds` in `crates/jolt-ui/src/lookup_popup.rs`.
- **Fork:** as wide as the widest row.

### A list of targets loses a pixel of its locations' place

- **IntelliJ:** the room left in a row goes to its name and its spacer, each rounded down (`BoxLayout`), so
  a location ends a pixel before the widest row's. The spacer is 14 wide instead of the 4 meant, from an
  empty panel's `FlowLayout` gaps (`TargetPresentationRenderer`).
- **Jolt:** `SPACER` and `location_end` in `crates/jolt-workbench/src/target_popup.rs`.
- **Fork:** all locations end at the same place.

### A list popup without a match grows

- **IntelliJ:** a filtered list with no row left takes the room of 10 rows and of a horizontal scroll bar
  that doesn't show (`ListWithFilter`, `AbstractPopup.calculateSizeForPack`).
- **Jolt:** `ListPopup::pack_height` in `crates/jolt-ui/src/list_popup.rs`.
- **Fork:** one row's height for "No matches found".

### The usages popup never uses its saved size

- **IntelliJ:** it stores the popup's size in the project's window state but reads it from the application's
  (`ShowUsagesAction`), so the popup always opens at its preferred size.
- **Jolt:** `crates/jolt-workbench/src/usage_view/popup.rs` stores none.
- **Fork:** remember the size.

### Find Usages' options have a check box that must stay checked

- **IntelliJ:** the only choice under "Find:" is Usages, and the Find button is disabled without it (`UsageOptionsDialog`).
- **Jolt:** `crates/jolt-workbench/src/usage_view/options_dialog.rs`.
- **Fork:** leave the group out, or fill it with the kinds of usages to look for.

### The usages popup's file names sit a pixel low

- **IntelliJ:** a cell is centered by its preferred height but laid out with the row's
  (`ShowUsagesTableCellRenderer.MyLayout`), so the file is a pixel below the line number and text.
- **Jolt:** `usages_table` in `crates/jolt-workbench/src/usage_view/popup.rs`.
- **Fork:** one baseline for the row.

### The usages popup's text column is padded by a fixed amount

- **IntelliJ:** the text's width has 21 pixels added, whatever the font.
- **Jolt:** `TEXT_PADDING` in `crates/jolt-workbench/src/usage_view/popup.rs`.
- **Fork:** the row's own insets.

### A mark's tooltip stays when the mouse goes down to the next mark

- **IntelliJ:** a move towards the tooltip keeps it, and one straight down the stripe can count as such
  (`MouseMovementTracker`), so the next mark's tooltip only shows after another move.
- **Jolt:** `show_for_stripe` in `crates/jolt-editor/src/editor/stripe_hover.rs`.
- **Fork:** in the stripe, show the mark's under the mouse.

### A preview's messages don't move with its text

- **IntelliJ:** the text is drawn 3 pixels to the left, the problems' messages aren't
  (`EditorFragmentRenderer`).
- **Jolt:** `render_preview` in `crates/jolt-editor/src/editor/stripe_hover.rs`.
- **Fork:** draw both at the same place.

### A click on a disabled item closes the menu

- **IntelliJ:** `BegMenuItemUI.doClick` closes the menu for any item, and a disabled one does nothing then. The system's menus stay
  open.
- **Jolt:** the same (`PopupMenu::choose`).
- **Fork:** leave the menu open.

### A titled popup over the caret's line leaves a gap

- **IntelliJ:** a popup that doesn't fit below the caret goes over its line, higher by `AbstractPopup.getSizeForPositioning`. That adds
  the title's height to the content's, which has the title in it already. So a titled popup ends 39 pixels above the line, and goes
  there although it would still fit below. A popup with a border drawn by its window (Islands Dark on macOS) also goes 2 pixels
  higher than needed, over the caret's line and over the status bar.
- **Jolt:** the same (`best_place` and `over` in `crates/jolt-ui/src/popup_window.rs`).
- **Fork:** place it by the size it is shown with.

### A click on the row under the mouse may do nothing in a list popup

- **IntelliJ:** `ListPopupImpl` selects a row only when the mouse comes to it from another row (`myLastSelectedIndex`), and chooses at
  the release only on the selected one (`MyList.processMouseEvent`). After an arrow key or a typed letter has moved the selection
  away, moving within the row under the mouse doesn't select it again, and a click there does nothing. The same goes for a click
  before the mouse has moved over a new popup.
- **Jolt:** the same (`hover_row` and `mouse_released` in `crates/jolt-ui/src/list_popup/mouse.rs`).
- **Fork:** let a press select the row under the mouse.

### The arrow keys don't scroll a menu taller than the screen

- **IntelliJ:** `JBPopupMenu` scrolls such a menu by the wheel and with the mouse at its edges only. The arrow keys go on to items
  that aren't in view. Its edges also fade into the background of lists (`JBColor.background`), which isn't the menu's.
- **Jolt:** the same, `scroll_level` and `fade` in `crates/jolt-ui/src/popup_menu.rs`.
- **Fork:** scroll to the item that the keys go to, and fade into the menu's background.

### A message of 327 letters has more room than it needs

- **IntelliJ:** `AlertDialog.wrapToScrollPaneIfNeeded` goes by the message's letters and its own line breaks, not by its lines once
  wrapped, and gives the pane the same height always. So one of 327 letters, seven lines, gets a pane as tall as eight.
- **Jolt:** the same, `Message` in `crates/jolt-ui/src/alert_dialog.rs`.
- **Fork:** wrap first, then scroll only what is taller than the pane.

### A message's height is taken for more room than it has

- **IntelliJ:** `AlertDialog` takes the message's height for the width that the layout gives it, but its lines then have less: the room of
  the caret, and with a "Don't ask again" box 4 points more. Where that makes one line more, the last one is cut off.
- **Jolt:** not copied: `Message` in `crates/jolt-ui/src/alert_dialog.rs` takes the height of the lines it shows.

### A menu item with a submenu is measured by other rules

- **IntelliJ:** `IdeaMenuUI` measures with whole-pixel glyph advances, other items with fractional ones, so
  a menu whose widest item has a submenu is some pixels too wide.
- **Jolt:** `item_widths` in `crates/jolt-ui/src/popup_menu.rs`.
- **Fork:** measure all items alike.

### A submenu's entry isn't always level with the item that opened it

- **IntelliJ:** a context menu's submenu that opens downward has its first entry level with its item. One that opens upward, where there
  is no room below, has its last entry 6 pixels above it: `OurPopupFactory.fixPopupLocation` (`LafManagerImpl.kt`) moves both up by half
  the menu's top inset, and `JMenu.getPopupMenuOrigin` leaves out the insets for both. In the main menu, which it doesn't move, the
  first entry is 3 pixels below its item.
- **Jolt:** the same, `submenu_origin` in `crates/jolt-ui/src/popup_menu.rs`.
- **Fork:** put the first or the last entry level with the item in all of them.

### The Problems tabs are 2 pixels wider on each side

- **IntelliJ:** a tab's title with a counter is an HTML table (`ProblemsViewPanel.getName`), and the style
  sheet's `table { border: none }` (`LafCssProvider`) makes Swing leave 2 pixels around it.
- **Jolt:** `TABLE_BORDER` in `crates/jolt-ui/src/content_tab.rs`.
- **Fork:** give these tabs the other tabs' insets.

### Only the first snippet of a fix has places to fill in

- **IntelliJ:** a server may send several snippets for a file, such as a name at its declaration and at its
  use. Only the first goes live, the others become plain text (`LspIntentionAction.findLiveSnippetEdit`).
- **Jolt:** `make_changes` in `crates/jolt-workbench/src/editor_area/commands.rs`.
- **Fork:** go through the places of all of them, those with the same number changing together.

### Deleting a word at empty quotes takes what follows them

- **IntelliJ:** Delete to Word End before `"",` also deletes the comma, and Delete to Word Start after `, ""` the
  comma before: `EditorActionUtil.getNextCaretStopOffset` looks for the closing quote in an iterator that
  has moved on to the next token.
- **Jolt:** not reproduced: only the quotes go (`next_quoted` in `crates/jolt-ui/src/words.rs`).
- **Fork:** keep it so.

### An older change of several files waits for every later one

- **IntelliJ:** undoing it is blocked by any later change of several files, even one of quite other files
  (`UndoRedoStacksHolder.collectClashingActions` looks at the last global command).
- **Jolt:** `undo_command` in `crates/jolt-workbench/src/editor_area/commands.rs`.
- **Fork:** only ask when the two have a file in common.

### Reset in all editors leaves some as they are

- **IntelliJ:** "Reset to 13pt in all editors" changes only the scheme's size, so an editor whose size was changed by
  Increase Font Size keeps its own (`ResetFontSizeActionBase.AllEditorsStrategy`). The size it goes back to is the one of the
  first start with the color scheme, not the Font page's (`ResetFontSizeAppInitListener`).
- **Jolt:** `reset_font_size` in `crates/jolt-editor/src/editor/font_size.rs`, `remember_font_size_to_reset` in
  `crates/jolt-settings/src/storage.rs`.
- **Fork:** clear every editor's own size, and reset to the Font page's.

### The font size balloon can close early

- **IntelliJ:** closing the balloon leaves its 5 second timer, which then closes the next one
  (`ZoomIndicatorManager.cancelBalloonAlarmRequest`).
- **Jolt:** `alarm` in `crates/jolt-workbench/src/editor_area/zoom_indicator.rs`.
- **Fork:** give each balloon its own timer, started again by each change.

### A list box is wider than its texts

- **IntelliJ:** a combo box with no size yet measures only the first 20 characters of values that are strings
  (`ComboBoxWithWidePopup.AdjustingListCellRenderer`). The rich copy's list of schemes has a marker as a value, which
  cut like that is no longer known and measured as it is, so the box is 53 pixels wider than its texts need.
- **Jolt:** `set_measured` in `crates/jolt-ui/src/combo_box.rs`, used by the Editor > General page.
- **Fork:** measure the texts that show.

### Copying a line selects it

- **IntelliJ:** Copy with nothing selected leaves the line selected, so that Paste right after it replaces the line by
  itself rather than doubling it (`CopyAction.prepareSelectionToCopy`; an advanced setting turns it off).
- **Jolt:** `select_lines_to_copy` in `crates/jolt-editor/src/editor/paste_text.rs`.
- **Fork:** leave the caret and selection alone.

### A badge on several icons sits in the middle of the last one

- **IntelliJ:** a badge's place is a share of the icon's width (`BadgeDotProvider.createShape`). On several icons in a
  row, as the Language Services widget shows them, that puts the dot on the last icon's middle, covering part of it.
- **Jolt:** `Badge::combined_bounds` and `IconRow` in `crates/jolt-ui/src/icon.rs`.
- **Fork:** put the dot in the last icon's corner, or give each server's icon its own dot.

### A language server's hierarchy has no name in its tab

- **IntelliJ:** the tab says "Callers of " and nothing more, the element made for the caret's place having no name
  (`LspFakePsiElement`, `HierarchyBrowserBaseEx.getContentDisplayName`).
- **Jolt:** names it by the server's answer (`HierarchyView::title` in `crates/jolt-workbench/src/hierarchy_view.rs`).
- **Fork:** done already; nothing to keep.

### The caret goes through a folded region's placeholder

- **IntelliJ:** Left and Right move through each character of the placeholder, though the caret's place in the text stays at
  the region's start (`CaretImpl.moveCaretRelatively`). A press inside the placeholder shows it there too.
- **Jolt:** steps over the placeholder at once (`jolt-editor/src/editor/folding.rs`).
- **Fork:** done already; nothing to keep.

### The Switcher offers keys that do something else

- **IntelliJ:** means to keep the keys that move in the lists from the tool windows, but takes the marks it leaves for them for
  free keys (`addForbiddenMnemonics`, `addShortcut` in `frontendSwitcherItemsCollector.kt`): Notifications shows N, and ⌃N
  moves down on macOS.
- **Jolt:** the same (`assign_mnemonics` in `crates/jolt-workbench/src/switcher.rs`).
- **Fork:** leave those keys out.

### Backspace in Recent Locations forgets a place

- **IntelliJ:** Delete and Backspace take the selected places out of the history even while something is typed, which also ends
  the search (`RecentLocationsAction.showPopup` registers both on the list): correcting a typo loses a place.
- **Jolt:** the same (`RecentLocations::key` in `crates/jolt-workbench/src/recent_locations.rs`).
- **Fork:** let Backspace edit the text while there is some.

### Recent Locations' texts don't follow what it shows

- **IntelliJ:** the count in the header isn't updated by a search, and "No matches found" shows without a search too, as
  `ListWithFilter` replaces the list's own "No recent locations found".
- **Jolt:** the same (`RecentLocations::render_header`, `render_list`).
- **Fork:** count what is shown, and use the list's own text.

### Recent Files' tool window list only gets wider

- **IntelliJ:** the pane keeps the widest width it had (`SwitcherScrollPane.getPreferredSize`), and an empty list asks for 256
  pixels (`JList.getPreferredScrollableViewportSize`): a search that leaves no tool window widens it for good.
- **Jolt:** the same (`Switcher::tools_width`).
- **Fork:** keep the width of the full list.

### Quick Definition's list of places has two backgrounds

- **IntelliJ:** the chooser is a combo box whose rows are drawn on the list's background (`ImplementationViewComponent`'s
  `LeftRightRenderer`), also in the box itself: a gray strip between two white ones. Its list has square rows without
  insets, as no other New UI list has.
- **Jolt:** the same (`ComboBox::keep_list_background`, `ListStyle::flat`).
- **Fork:** draw the box's value on the box's background, and give the list the usual rows.

### Live templates at several carets stop at their first variable

- **IntelliJ:** with more than one caret a template isn't interactive (`TemplateState.isInteractiveModeSupported`): each caret stays
  after its template's first variable, and Tab doesn't go to the next. A template whose text starts with variables that need
  filling in is of little use then.
- **Jolt:** the same (`Editor::expand_each` in `crates/jolt-editor/src/editor/live_templates.rs`).
- **Fork:** go through the variables at all carets together.

### Postfix templates keep parentheses that aren't needed

- **IntelliJ:** Java's templates put the expression in as it is written, so `(b).while` becomes `while ((b))` and
  `(!b || c).else` negates into a condition in two pairs. An expression in parentheses isn't offered `arg`, `opt` and others that
  the same one without them is (`JavaPostfixTemplatesUtils`).
- **Jolt:** the same (`Site::templates` in `crates/jolt-editor/src/postfix.rs`).
- **Fork:** leave out the outer pair where the template has its own, and offer the same templates for both.

### Built-in postfix templates can only get another key

- **IntelliJ:** Edit on a built-in template opens a dialog with nothing but its key, and Duplicate answers "This template cannot be
  duplicated", or is gray for those whose class doesn't know its provider (`PostfixTemplatesConfigurable`, `PostfixTemplate`'s
  constructors). So none can be the start of an own one.
- **Jolt:** the same, with the balloon for all of them (`crates/jolt-settings/src/pages/postfix_templates`).
- **Fork:** let Duplicate make an own template of those that are plain text, as most are.

### Pointing at an action on save hides its name

- **IntelliJ:** the links that show only while the mouse is over a row of Tools | Actions on Save take their room from the
  action's name, which becomes "Reformat ..." or shorter, although the column beside it is mostly empty: it is made as wide as the
  longest text it may have (`ActionOnSaveColumnInfo`, `ActivatedOnColumnInfo`).
- **Jolt:** the same (`crates/jolt-settings/src/pages/actions_on_save.rs`).
- **Fork:** put the links on the second line, or always show them.

### A broken line switches a whole `.editorconfig` off

- **IntelliJ:** a line that is neither a section nor `name = value` (a section without its `]`, a stray word) makes the
  parser give up on the file: nothing in it counts, and the files above it aren't read. Nothing tells why
  (`EditorConfigLoadErrorHandler`, `EditorConfigPropertiesService`).
- **Jolt:** the same, in `ConfigFile::parse` (`crates/jolt-workbench/src/editor_config/file.rs`).
- **Fork:** skip the line, as the specification says, and mark it in the editor.

### The navigation bar stays where it was looked through

- **IntelliJ:** going into folders in the navigation bar's lists changes the bar. It goes back to the current file only once
  that changes: leaving the bar with Escape, or choosing the file that is open already, leaves another path in it
  (`NavBarVmImpl`'s `contextItems.distinctUntilChanged()`).
- **Jolt:** the same, by `NavBar::follow`'s `followed` in `crates/jolt-workbench/src/nav_bar.rs`.
- **Fork:** go back to the current file when the bar loses the focus.

### Typing in a filtered list doesn't select the best match

- **IntelliJ:** as a letter narrows the list, the first row is selected, however well another matches; only as rows come back,
  after Backspace, is the best among those selected (`NameFilteringListModel.refilter`, `ListWithFilter`).
- **Jolt:** the same, by `ClosestMatch` in `crates/jolt-ui/src/closest_match.rs`.
- **Fork:** always select the best match.

### Backspace in the navigation bar's list deletes the file

- **IntelliJ:** Delete's shortcut on macOS is Backspace alone too, and the list's data context has the selected file. Taking
  back a typed letter asks to delete the file (`NavBarPopup`'s list, `ListWithFilter`).
- **Jolt:** takes back the letter (`NavBar::open_pending` in `crates/jolt-workbench/src/nav_bar.rs`); ⌘⌫ deletes.

### Enter after the last item of a YAML list doesn't always go on with it

- **IntelliJ:** Enter after `- a` starts the next item, but not at the very end of a file for a list at the margin, nor after the
  first item of a list that starts in another's line (`- - a`): there the formatter finds no list to go on with
  (`YAMLEnterAtIndentHandler`, `YAMLFormattingContext`).
- **Jolt:** the same, in `Code::yaml_place` (`crates/jolt-editor/src/smart_keys/yaml.rs`).
- **Fork:** always start the next item.

### Enter in an empty YAML item can leave more than the list

- **IntelliJ:** Enter after a lone `- ` takes the hyphen away and goes to the column of the key that the list is in, so a line
  written there goes on with the mapping. With text after the caret (`- |a`) the hyphen goes all the same, which takes the text out of
  the list (`YAMLEnterAtIndentHandler.preprocessEnter`).
- **Jolt:** the same, by `Code::empty_item_before` (`crates/jolt-editor/src/smart_keys/yaml.rs`).
- **Fork:** with text after the caret, put an empty item above it.

### Moving a key out of a YAML item's first line breaks the item

- **IntelliJ:** Move Statement swaps whole lines, so in `- a: 1` with `b: 2` below it, moving `b` up puts it before the hyphen
  (`YAMLStatementMover`).
- **Jolt:** the same, by `Text::yaml` (`crates/jolt-syntax/src/moving/yaml.rs`).
- **Fork:** swap what is after the hyphen, and leave the hyphen in its place.

### Lines pasted into a YAML list go to the outermost one

- **IntelliJ:** several lines pasted into an item become items at the column of the line's first hyphen, which for `- - a` is the
  outer list's (`YAMLCopyPasteProcessor.fixOffset`). It also does that in the value of an item's key (`- run: `).
- **Jolt:** the same, in `Code::pasted_in_yaml` (`crates/jolt-editor/src/smart_keys/yaml_pasting.rs`).
- **Fork:** the innermost hyphen, and no items for the value of a key.

### Web addresses are found by different rules in each language

- **IntelliJ:** each language has its own rule for which texts may hold addresses. In JSON an address as a property's value is a link,
  but one in an array isn't (`JsonWebReferenceContributor`). An address that starts with `HTTPS://` isn't found, and one that
  starts with `www.` only in Markdown (`URLUtil`, `IssueNavigationConfiguration`).
- **Jolt:** the same, in `address_parts` (`crates/jolt-syntax/src/addresses.rs`) and `web_links`
  (`crates/jolt-editor/src/web_links.rs`).
- **Fork:** one rule for every comment and string.

### A highlighted placeholder has slivers beside its border

- **IntelliJ:** the background of a placeholder with a search match is filled up to the fraction of a pixel, and its border isn't
  (`EditorPainter.paintFoldingBackground`), so on some lines a column of the background shows outside of the border.
- **Jolt:** both end at the same pixel (`paint_placeholder_problems` in `crates/jolt-editor/src/editor/diagnostics.rs`).
- **Fork:** nothing to do.

### Problems around folded text stop at its placeholder

- **IntelliJ:** an error that goes on at both sides of folded text isn't shown on the placeholder, and neither is one that starts in it,
  while one that is all in it is (`EditorPainter.getInnerHighlighterAttributes`).
- **Jolt:** the same, by `PaintedDiagnostic::on_placeholder`.
- **Fork:** go through the placeholder.

### The mouse wheel steps a spinner by three

- **IntelliJ:** `JBIntSpinner.mouseWheelMoved` adds `getUnitsToScroll`, which is meant for lines of text: 3 for each notch. Numbers
  between can't be reached with the wheel. Spinners of numbers with a fraction don't take the wheel at all.
- **Jolt:** `Spinner` in `crates/jolt-ui/src/spinner.rs` does the same.
- **Fork:** one step for each notch, in both.

### A double click on a tool window's divider does nothing

- **IntelliJ:** `ThreeComponentsSplitter.Divider` has code that gives both sides the same room on a double click, but the
  splitter's mouse listener (`MyMouseAdapter`) passes on presses, releases and moves only, so it never runs.
- **Jolt:** the same: `area_divider` in `crates/jolt-workbench/src/workbench/docked_areas.rs` can only be dragged.
- **Fork:** a double click could put back the tool window's usual size.
- The same goes for the divider between two tool windows that share an area (`OnePixelDivider.MyMouseAdapter`): a double click
  would halve the area, and one with ⌘ put the two beside or above each other. Its own line takes clicks, but between islands it
  has no width. Jolt: `render_docked` in `crates/jolt-workbench/src/workbench/docked_areas.rs`. A fork should take them in the
  whole zone around the line.

### A cut-off tool window name fades to the wrong color

- **IntelliJ:** the end of a name too long for its bar fades to the bar's plain color, or the button's when it is hovered or selected,
  over the project color's gradient behind the bar (`SquareStripeButtonLookHorizontalText.paintIcon`). The last pixels stand out.
- **Jolt:** the same (`workbench/stripes.rs`, `fade`).
- **Fork:** fade the text's own opacity.

### The balloon of a tool window without a button

- **IntelliJ:** with the More button on the right bar the balloon points at the button's far edge, the frame's. It doesn't fit there, so
  it loses its pointer and covers the button. While the bars are hidden it is off the middle by the gap at the frame's side, counted
  twice (`ToolWindowManagerNotifications.findBallonAlignment`, `createPositionTracker`).
- **Jolt:** the same (`workbench/stripes.rs`, `balloon_target`).
- **Fork:** point at the button's near edge; center it.

### Restoring a layout measures tool windows in the middle of a change

- **IntelliJ:** when a layout turns the widescreen arrangement off and hides one of two tool windows at a side, the other one takes
  the width it has just then (`ToolWindowPane.removeDecorator`, `getComponentWeight`), before the splitters are laid out again.
  It can end up 30 px wide.
- **Jolt:** it keeps its width (`DockedAreas::remove` in `crates/jolt-workbench/src/workbench/docked_areas.rs`).
- **Fork:** it could take the width the layout has for it. Both keep the present one when another tool window hides.

### Merge and Pull can be made smaller than what they show

- **IntelliJ:** both dialogs set their window's least size to 200×60 (`GitMergeDialog`, `GitPullDialog`: `window.minimumSize`), so
  they can be shrunk until their fields and buttons are cut off. The other Git dialogs stop at their content's least size.
- **Jolt:** the same (`DialogOptions::window_min_size` in `merge_dialog.rs` and `pull_dialog.rs`).
- **Fork:** the content's least size for them as well.

### The file in the main toolbar has a hover color of its own, for a while

- **IntelliJ:** without the project gradient the selected file's widget is filled with `MainToolbar.Dropdown.background` under the
  pointer (`FilenameToolbarWidgetAction`): darker than the bar in Islands Dark, invisible with a dark header. Changing the theme
  gives it the other widgets' color (`AbstractToolbarComboUI.setUIDefaults`), until the next start.
- **Jolt:** the first color, always (`main_toolbar::dropdown::file_hover_background` in `current_theme.rs`).
- **Fork:** the other widgets' color.

### The project's path in the title waits for the next opening

- **IntelliJ:** "Always show full path in window header" changes the file's part of a window's title at once, the project's part only
  when the project is opened again (`FrameTitleBuilder.getProjectTitle`, asked once per frame).
- **Jolt:** the same (`Workbench::project_title`).
- **Fork:** change both.

### "Checked files will be overwritten" without check boxes

- **IntelliJ:** a copy onto existing files lists them under that text, but the list is a plain one: the selected files are overwritten,
  and none is selected at first (`ModPlanCopyRefactoring`'s question). A move asks about the same with Skip and Overwrite buttons.
- **Jolt:** the same (`ExistingFiles` in `transfer_dialogs.rs`, `SkipOverwrite` in `transfers.rs`).
- **Fork:** one dialog with check boxes for both.

### Path completion doubles a folder

- **IntelliJ:** Tab before a separator inserts the folder and keeps the rest of the old name: `sr|/links` becomes `sr/src/links`. The
  best match is chosen by comparing the uppercased name with what was typed, so lower case never matches, and none is chosen
  where a folder's own content is listed (`FileTextFieldImpl`).
- **Jolt:** the same (`path_completion.rs`).
- **Fork:** replace the whole name, and select the first match.

### The history list of the target folder ignores the pointer

- **IntelliJ:** Enter takes the row chosen with the arrows, not the hovered one; the row that is the field's text isn't marked; an
  empty history opens as a blank box.
- **Jolt:** the same (`ComboBox::set_swing_popup`, `ListStyle::empty_height`).
- **Fork:** follow the pointer, and don't open an empty list.

### A list over a table's cell starts at its first value

- **IntelliJ:** the list that a cell of the code style's tables opens has a tick at the cell's value, but the selection at the first one,
  so Enter changes the value (`JBComboBoxTableCellEditorComponent`). The cell is empty while the list is open.
- **Jolt:** the same (`CellList::over_cell` in `crates/jolt-ui/src/editable_table/cells.rs`).
- **Fork:** select the cell's value, and keep showing it.

### Escape in a cell's combo box closes the dialog

- **IntelliJ:** `ComboBox.registerCancelOnEscape` ends the editing of a cell only if the box knows its editor (`tableCellEditor`), which
  `ComboBox.registerTableCellEditor` sets. `DefaultCellEditor` and `ComboBoxCellEditor` don't, so Escape closes the whole dialog, as in
  Edit Template Variables. A box that only offers values also takes the first one for a value it doesn't know.
- **Jolt:** not reproduced. Escape gives the cell its old value back, and an unknown value stays (`crates/jolt-ui/src/editable_table.rs`).
- **Fork:** keep it so.

### Combo boxes scroll to their choice in two ways

- **IntelliJ:** the first time a plain list opens, the chosen row is at its top; later the list stays where it was, scrolled just as far as
  the row needs (`BasicComboPopup.show`, `ensureIndexIsVisible`). The lists with speed search open with the row in the middle.
- **Jolt:** the same (`ComboBox::open`, `ListPopup::select_from`).
- **Fork:** the middle, always.

### A combo box's list gets wider the second time

- **IntelliJ:** in the dark themes the list loses its border when it first opens, as macOS draws one, but its width was taken with the
  border left out. From the second opening on a list as wide as its texts is 2 px wider (`CustomComboPopup`, `ComboPopup.border`).
- **Jolt:** the same (`ComboBox::popup_sides`).
- **Fork:** one width.

### A list with one row is as tall as its box

- **IntelliJ:** the lists with speed search are at least as large as their box (`DarculaJBPopupComboPopup`), so a single row without
  insets has a strip of background under it.
- **Jolt:** the same (`ListStyle::min_height`).
- **Fork:** as tall as the row.

### ↑ does nothing on a closed combo box

- **IntelliJ:** ↓ opens the list; ↑ is left out, as are both as a way to step through the values (`DarculaComboBoxUI`).
- **Jolt:** the same (`ComboBox`).
- **Fork:** open with either.

### Dragged files: counting and refusing

- **IntelliJ:** the image of 20 or more rows shows 11 of them and "and {n − 10} more files" (`ProjectViewDragImageUtil`). Rows on which a
  drop does nothing are outlined all the same: the files' own folder, or a file under files from another app. The outline isn't cut
  off at the tree's edge.
- **Jolt:** the same (`project_view/dragging.rs`, `tree/dragging.rs`).
- **Fork:** count right, and outline only where something would happen.

### The Live Templates page drags an image wider than its row

- **IntelliJ:** the image is made from a check box with a border that the tree's own rows don't have: 4 px of empty room at its end.
- **Jolt:** not reproduced: the image is as wide as the row.

### The ignore menu overlooks files that no .gitignore covers

- **IntelliJ:** `IgnoreFileActionGroup` offers the `.gitignore` files that all chosen files have in common, but leaves out of that
  the files that have none above them. With such a file among them, the menu offers one that can't cover it.
- **Jolt** does the same (`context_menus::present_ignore_group`).
- **Fork** could offer only what covers every chosen file, or a new file at the root.

### Deleting a folder skips safe delete

- **IntelliJ:** files are deleted through a dialog that offers a usage search; a folder, or files with a folder among them, through a plain
  question that warns Undo may not bring all back, though it does (`DeleteHandler.deletePsiElement`).
- **Jolt:** the same (`Workbench::confirm_delete`).
- **Fork:** one dialog, and no warning where everything is kept.

### A combo box's text is kept by a press, not by a key

- **IntelliJ:** a press on an editable box's arrow keeps the text typed (`BasicComboPopup.togglePopup`); a key that opens the list puts the
  chosen item back (`ComboBox.setPopupVisible`). The row selected isn't the item typed.
- **Jolt:** the same (`ComboBox::open_by_press`, `ComboBox::open`).
- **Fork:** keep the text, and select the item it names.

### ⌃Space does nothing in an empty branch field

- **IntelliJ:** completion in the branch fields has nothing to offer without a text, asked for or not (`ComboBoxWithAutoCompletion`).
- **Jolt:** the same (`Editor::ask_for_completion`).
- **Fork:** list every branch.

### The Branches popup shortens a name that fits

- **IntelliJ:** the hint over a cut-off branch has room for its whole name, but shows the end as "…". The name is shortened by the
  widths of its characters, each rounded to a whole point, so a long one seems wider than it is (`GitBranchesTreeRendererClipper`,
  `getAvailTextLength`). In the row itself the name is cut before the arrow, without dots.
- **Jolt:** the same (`clipped_name` in `branches_popup.rs`).
- **Fork:** measure the whole name: dots in the row where it is cut, and the full name in the hint.

### New Worktree's entry shows the branch's whole name

- **IntelliJ:** the other actions on a branch shorten a long name to 40 characters, New Worktree doesn't (`GitCreateWorkingTreeAction`),
  so the list of actions becomes as wide as the name.
- **Jolt:** the same.
- **Fork:** shorten it as the others do.

### New Worktree tells of an error after Cancel

- **IntelliJ:** Cancel in the question about a branch that another worktree has leads to the notification "Worktree creation failed" with
  git's error (`GitCreateWorkingTreeService.createGitWorkingTree`).
- **Jolt:** the same (`ask_to_share` in `worktree_operations.rs`).
- **Fork:** nothing after Cancel.

### New Worktree names the wrong branch as taken

- **IntelliJ:** starting from `origin/x` while a local `x` exists, the error is "Local branch origin/x already exists": it has the remote
  branch's name (`GitWorkingTreeDialog.validateExistingRefOnApply`).
- **Jolt:** the same (`problem` in `new_worktree_dialog.rs`).
- **Fork:** name the local branch.

### A row of the rebase dialog grows by a pixel once its message was edited

- **IntelliJ:** after editing, the row gets a fixed height of 22 (`GitRebaseCommitsTableView.removeEditor`), where the table's
  rows are 21 high. Pressing anywhere on the empty edge around the message field starts changing its height, not only at the lower edge,
  where the pointer shows it (`HeightResizeMouseListener`).
- **Jolt:** the same (`CELL_HEIGHT` in `crates/jolt-workbench/src/interactive_rebase/cells.rs`, `message_editor.rs`).
- **Fork:** give the row its height back, and start only where the pointer shows it.

### Commit and Rebase leaves the fixup commit at the end

- **IntelliJ:** "Commit and Rebase…" after Fixup or Squash Into opens the list of an interactive rebase without `--autosquash`
  (`GitRebaseCheckinHandlerFactory`, `GitRebaseParams.editCommits`). Unless git's `rebase.autoSquash` is on, the new commit is the last
  one there, to be picked, and has to be moved and marked by hand.
- **Jolt:** the same (`Workbench::rebase_after_commit`).
- **Fork:** always put it below its commit.

### Rebase's --root forgets a commit typed

- **IntelliJ:** `--root` makes the upstream field one that isn't edited (`GitRebaseDialog.updateUpstreamField`). It shows the branch its
  text names; a hash or another text goes, and is still gone once `--root` is switched off.
- **Jolt:** the same (`ComboBox::set_editable`).
- **Fork:** keep the text, and show it gray.

### Merge mixes local and remote branches

- **IntelliJ:** the list is meant to have the local branches first, but tells the remote ones by a "remotes/" their names no longer
  have, so all are sorted together (`GitMergeDialog.splitAndSortBranches`). Rebase has the local ones first.
- **Jolt:** the same (`MergeDialog::new`).
- **Fork:** the local ones first.

### A remote's HEAD is a branch, unless the remote is origin

- **IntelliJ:** only `origin/HEAD` is left out of the branches (`GitRepositoryReader`, `GitLogUtil`), not `other/HEAD`.
- **Jolt:** the same (`jolt_git::Repository::refs`).
- **Fork:** leave them all out.

### Pull offers a branch the remote doesn't have

- **IntelliJ:** choosing another remote selects the tracked branch's name, whether or not that remote has it, which is then an error
  (`GitPullDialog`).
- **Jolt:** the same (`branch_to_select` in `crates/jolt-workbench/src/pull_dialog.rs`).
- **Fork:** select a branch the remote has.

### Rebase's size depends on the order its options are chosen in

- **IntelliJ:** choosing `--onto` and then a branch to switch to gives a dialog 572 pixels wide, the other way round 614: each option sets the
  widths of the fields it moves only (`GitRebaseDialog.updateTopPanel`, `updateBottomPanel`).
- **Jolt:** the same (`FieldPlaces` in `crates/jolt-workbench/src/rebase_dialog.rs`).
- **Fork:** one layout for each combination.

### Branch fields are as wide as part of a made-up name

- **IntelliJ:** their width comes from "origin/long-enough-branch-name", of which only the first 20 characters count unless the box is measured
  again once it shows (`ComboBoxWithWidePopup.AdjustingListCellRenderer`). So the same field is 178 or 253 pixels wide, and longer names
  are cut off in its list.
- **Jolt:** the same (`ComboBox::set_prototype`).
- **Fork:** a width from the longest branch, up to a limit.

### Choosing a color scheme asks about the theme only in Quick Switch

- **IntelliJ:** a scheme of the other darkness asks whether to change the theme too when it is chosen in Quick Switch Scheme
  (`QuickChangeColorSchemeAction`), and says nothing on the Appearance page. Yes takes the theme the scheme comes with, else the usual dark or
  light one, not the preferred one.
- **Jolt:** the same (`crates/jolt-workbench/src/workbench/quick_switch.rs`, `crates/jolt-settings/src/pages/appearance.rs`).
- **Fork:** one way to choose a scheme, with the preferred theme.

### The Appearance page applies half of itself at once

- **IntelliJ:** the theme and Sync with OS take effect when they are chosen, and Cancel doesn't take them back; everything else on the
  page waits for Apply (`AppearanceConfigurable`).
- **Jolt:** the same (`crates/jolt-settings/src/pages/appearance.rs`).
- **Fork:** show the theme at once, and restore the old one on Cancel.

### Color scheme changes get lost

- **IntelliJ** (`ColorAndFontOptions`, `SchemesModel`, `SettingsEditor`):
  - A scheme switched, changed or deleted on a page below Color Scheme is silently dropped by OK and Apply when the page Color
    Scheme itself was opened and left unchanged ("leave-state=false" in the log).
  - A copy saved with Apply and deleted before the dialog closes comes back.
  - "Revert changes" shows after only looking at some schemes, and stays after a change was taken back.
- **Jolt:** none of it: every change is saved, and only real ones count (`color_scheme/model.rs`).

### The Faded effect depends on luck

- **IntelliJ:** Faded is saved as -1, which it can't read again. It is painted only when it is the *main* effect of all the
  attributes that apply, which with several depends on a hash map's order, and by the darkness of the global scheme
  (`EditorPainter`, `TextAttributes`).
- **Jolt:** saves it as 6, and fades whenever any of the attributes is faded, by the shown scheme's darkness
  (`editor/highlighting.rs`).

### The Color Scheme pages change size with what was looked at

- **IntelliJ:** the options tree, the sample and the description panel take heights and widths that depend on the options chosen
  before (`OptionsPanelImpl`). The font combo box counts the room of its loading spinner until it is laid out again. The scheme's name
  field gets *wider* (224 instead of 200) when the row doesn't fit. A page opened with a remembered option shows the tree scrolled
  sideways and the sample away from its first line.
- **Jolt:** the same (`color_scheme/page.rs`, `description.rs`, `schemes_panel.rs`).
- **Fork:** one fixed layout with room for the largest description.

### Some colors of a scheme change nothing

- **IntelliJ:** the General page offers colors that the New UI or the Islands themes no longer read: Selected Tab, its underline and
  their inactive ones (`IslandsTabTheme` takes the theme's), the information and error hint (`HintUtil`). The one for tooltips counts
  only for those shown as balloons (`IdeTooltipManager`), not for the usual ones (`HelpTooltip`).
- **Jolt:** the same (`color_scheme/options.rs`, `islands_tab.rs`, `balloon.rs`).
- **Fork:** leave them out of the page, or have them count everywhere.

### Small oddities of the Color Scheme pages

- **IntelliJ, and the same in Jolt:**
  - The hand cursor shows over all of the sample, also where a click chooses nothing.
  - The list of effects stays enabled while the values are inherited.
  - Exporting leaves out changes that aren't applied yet, and an unchanged bundled scheme is exported as little more than its name.
  - Recent colors stop being added once there are 20 (`ColorPicker`).
  - The VCS page has another description panel than the others, without styles and effects.
  - In its sample, a removed lines' marker reacts only on the line below it.
- **Fork:** the hand only over places with an option; export what is shown; drop the oldest recent color.

### A redirection is a condition in shell files

- **IntelliJ:** `>` and `<` get the conditional operators' key wherever they stand, nothing within a here document has a color, and a
  variable after `!` in `[[ ]]` is colored as a command (`ShSyntaxHighlighter`, `ShAnnotator`).
- **Jolt:** not copied: its own rules (`crates/jolt-syntax/queries/bash.scm`).

### A status balloon wider than its window

- **IntelliJ:** a long message is cut off at the window's edge after its first wrapped line (`BalloonImpl`).
- **Jolt:** shortens the text with "…" (`crates/jolt-ui/src/label_balloon.rs`).

### The Keymap page can't get narrower than its conflicts line

- **IntelliJ:** the line naming the conflicting shortcuts sets the page's least width (`KeymapPanel`), so the settings dialog's
  divider stops there.
- **Jolt:** the same (`KeymapPage::minimum_width`).
- **Fork:** cut the line off with "…".

### Distraction free mode swaps the options themselves

- **IntelliJ:** entering the mode overwrites the settings for bars, tabs and the editor and keeps the old values aside
  (`DistractionFreeModeController`). The settings pages show the mode's values meanwhile, and a crash in between is only repaired by
  leaving the mode.
- **Jolt:** the same (`crates/jolt-settings/src/view_modes.rs`).
- **Fork:** lay the mode's values over the settings instead of replacing them.

### Center View is half of distraction free mode

- **IntelliJ:** "Toggle Center View" turns on the registry value that distraction free mode is told by (`EditorCenterViewToggleAction`,
  `editor.distraction.free.mode`). After it the menu offers "Exit Distraction Free Mode", which swaps in options that were never put
  aside, and Zen mode counts as on in full screen.
- **Jolt:** the same (`toggle_center_view` in `crates/jolt-settings/src/view_modes.rs`).
- **Fork:** make centering an option of its own that the modes turn on.

### Very long lines are wrapped by force

- **IntelliJ:** a text with a line of over 100,000 characters is soft-wrapped whether or not that is wanted, with a banner saying that it is
  for the editor's performance (`SoftWrapModelImpl.shouldSoftWrapsBeForced`, `ForcedSoftWrapsNotificationProvider`).
- **Jolt:** does the same (`Editor::wrap_if_very_long` in `projection.rs`), though it lays out only what shows of an unwrapped line.
- **Fork:** leave such lines as the settings have them, or offer the wrapping in the banner.

### Centered text wraps past the right margin

- **IntelliJ:** with soft wraps, centered text gets the margin's columns times a space's width rounded to whole pixels
  (`DefaultVisibleAreaWidthProvider`, `EditorUtil.getPlainSpaceWidth`): 123 columns of 7.8 px for a margin at 120.
- **Jolt:** the same (`Editor::centered_width`).
- **Fork:** count columns.

### Undoing "Restore Preview Text" loses the bold parts

- **IntelliJ:** the Font page's preview forgets which parts are bold when its whole text is replaced
  (`FontEditorPreview.PreviewTextModel.documentChanged`), so undoing Restore Preview Text brings back the text without them.
  Toggling bold can't be undone at all.
- **Jolt:** the same (`PreviewText::changed` in `editor/font_sample.rs`).
- **Fork:** keep the bold parts with each undo step.

### A selected line break ignores the letter spacing

- **IntelliJ:** the selection reaches past a line's end by the width of an M without the letter spacing
  (`EditorPainter.stubWidth`), so with spacing it is narrower than any character.
- **Jolt:** the same (`EditorMetrics::stub_width`).
- **Fork:** use a space's width with its spacing.

### The task panels over the editors don't scale with the UI

- **IntelliJ:** the form (`PresentationModeProgressPanel.form`) gives the texts 209 px and gaps of 5 and 10 px at any scale, so at the
  175 % of presentation mode, which it is made for, texts are cut off after half of the bar. The panels have no background either, so
  they are hard to read over text.
- **Jolt:** the same (`crates/jolt-workbench/src/workbench/process_balloons.rs`).
- **Fork:** scale the form, and give the panels a background.

### Zooming rounds every size apart

- **IntelliJ:** "Zoom IDE" multiplies each size and font size by the scale and rounds it (`JBUIScale.scale`), and misses some: the gaps
  in menus (`BegMenuItemUI`), the margins of editor tabs, the project widget's gap between icon and text. Proportions change a
  little with each step, and texts may be cut off.
- **Jolt:** differs on purpose: the windows report a larger screen scale (`crates/jolt-platform/src/scaled_window.rs`), so everything
  scales alike.

### The "Clear Read-Only Status" dialog's list has a fixed height

- **IntelliJ:** the list is given a preferred size of 500 by 400 (`ReadOnlyStatusDialog.getDialogPreferredSize`), whatever it holds.
  With one file it scrolls over nothing, its scroll bar covers the end of the path, and past 16 files the last ones can't be reached.
- **Jolt:** at least as high (`JbList::with_least_height` in `crates/jolt-workbench/src/read_only_status.rs`), but as high as its rows
  need, so every file can be reached.
- **Fork:** no height of its own.

### The "Clear Read-Only Status" dialog offers what can't be chosen

- **IntelliJ:** version control integration, its change list and "Set active" always show, although only version controls with a
  checkout step use them, and Git isn't one. "Set active" can even be checked, to no effect.
- **Jolt:** the same (`crates/jolt-workbench/src/read_only_status.rs`).
- **Fork:** leave them out.

### A zoom without a percent sign counts as a change

- **IntelliJ:** the Appearance page compares the zoom field's text with the stored value's (`"160"` with `"160%"`,
  `AppearanceConfigurable.kt`), so Apply stays enabled although the value is applied as it is typed.
- **Jolt:** the same (`crates/jolt-settings/src/pages/appearance.rs`).
- **Fork:** compare the numbers.

### Centered text ignores the scroll bar and the minimap

- **IntelliJ:** the distraction free margin is half of what the editor's width leaves beside the right margin
  (`EditorGutterComponentImpl.updateSize`), so a file with a wide right margin isn't centered by its text.
- **Jolt:** the same (`GutterLayout::extra_width_to_center`).

### Closing a tab with two quick clicks hides the tool windows

- **IntelliJ:** the second press counts as a double click on what moved under the pointer, another tab or the empty part of the row,
  and that hides all tool windows (`EditorTabbedContainer`, `TabMouseListener`).
- **Jolt:** the same (`EditorArea::double_click_tabs` in `crates/jolt-workbench/src/editor_area/groups.rs`).
- **Fork:** count clicks on one tab only, and start again after a close.

### Maximizing a split leaves the others scrolled by chance

- **IntelliJ:** the dividers move in steps of 16 ms (`MaximizeEditorInSplitAction`), and at each one an editor scrolls its caret
  back into view, by an amount that depends on the step's size. How many steps there are depends on the computer's load.
- **Jolt:** the same (`EditorArea::move_splitters`).
- **Fork:** keep each editor's first row, and scroll to the caret once at the end.

### A view's name takes its arrow's place

- **IntelliJ:** in a narrow Project window the view's name gets all the room, so the arrow that says it opens a list is
  the first thing to go (`ContentComboLabel`).
- **Jolt:** the same (`Workbench::render_tool_window`).
- **Fork:** shorten the name first and keep the arrow.

### The arrow keys select a disabled segment

- **IntelliJ:** `SegmentedButtonComponent.moveSelection` goes to the next segment without looking whether it is enabled, though a click
  can't select it and `SegmentedButtonImpl.setSelectedItem` refuses it.
- **Jolt:** `moved` in `segmented_button.rs` does the same.
- **Fork:** pass over disabled segments.

### A text in a progress bar can't be read

- **IntelliJ:** a progress bar can have a text (`setStringPainted`), black over what is done and in the pale color of selections over the
  rest, which can't be read in the Islands themes. An upright one is drawn over itself. Nothing in IntelliJ uses it.
- **Jolt:** not ported (`progress_bar.rs`).
- **Fork:** if a bar needs a text, draw it in the colors of labels and of default buttons.

### A press doesn't focus a segmented button

- **IntelliJ:** its segments are toolbar buttons (`ActionButton`), which don't take the focus, so only Tab gets it to the segmented
  button. After a click the arrow keys still go to what was focused before. Check boxes, combo boxes and switches take it.
- **Jolt:** `segmented_button.rs` does the same.
- **Fork:** focus it when a segment is pressed.

### On/off switches don't react to the mouse

- **IntelliJ:** `DarculaOnOffButtonUI` has icons for on, off, focused and disabled, but none for hovered or pressed.
- **Jolt:** `on_off_button.rs` does the same.
- **Fork:** give them a hovered and a pressed look, and slide the notch.

### A disclosure button counts its focus room twice across

- **IntelliJ:** `DarculaDisclosureButtonUI.getPreferredSize` adds the border's insets to a width that has them already, so that a button
  as wide as its text has 6 pixels more between the text and the arrow than its gap says.
- **Jolt:** `DisclosureButton::preferred_size` does the same.
- **Fork:** add them once.

### A password shows where its words are

- **IntelliJ:** moving by words goes to the ends of a password (`NextPrevWordHandler`), but Delete to Word Start and End
  (`EditorActionUtil`) stop at its words, so that they show how many there are and how long.
- **Jolt:** `TextField` does the same.
- **Fork:** delete everything on that side of the caret.

### A click on a password's dot always goes before it

- **IntelliJ:** Swing's password view puts the caret in front of the dot that was clicked, also at its right half, where a click in any other
  text goes to the nearer side.
- **Jolt:** `Row::closest` does the same.
- **Fork:** go to the nearer side.

### A multi-select combo box hides what doesn't fit

- **IntelliJ:** `MultiSelectComboBox` lays its chosen items out in a `FlowLayout` in a box of one line. Those that don't fit go to a
  second row below the box, where nothing shows them or says that there are more. Tab passes over the box, its crosses don't answer the
  mouse, and an item taken out goes to the end of the list instead of its place.
- **Jolt:** `multi_select_combo_box.rs` does the same.
- **Fork:** say how many more there are, or grow by a line; let Tab stop at the box and Backspace take out the last item; give the
  crosses their hovered icon; keep the list in the items' order.

### A Got It tooltip's icons vanish in Islands Dark

- **IntelliJ:** `GotItComponentBuilder.adjustIcon` recolors every icon, those in the text too: fills with the theme's `iconFillColor`,
  strokes with `iconBorderColor`. In Islands Dark the first is the tooltip's own background, and most icons are drawn with fills alone, so
  that they leave an empty place. The arrow of a link to the browser, whose fill is marked as a stroke, is white inside a text, and in
  the link's color below one.
- **Jolt:** `got_it_tooltip.rs` does the same (`IconLook`).
- **Fork:** use the dark icons on a dark tooltip.

### A focused Got It button looks like any other

- **IntelliJ:** `GotItComponentBuilder.withFocus` gives the button the focus, but the button's `gotItButton` look has no focus ring, so that
  nothing says what Enter will press. The place of a link's icon doesn't answer the mouse either, nor does the gap before it.
- **Jolt:** `Button::got_it` and `LinkLabel::icon` do the same.
- **Fork:** draw the ring, and let the whole link answer.

### An inline banner's buttons look pressed too late

- **IntelliJ:** `InlineBanner.createInplaceButton` keeps the look of the mouse over a button while it is held down, and shows the pressed
  one for 300 ms after the click. A button that takes the banner away never shows it.
- **Jolt:** `inline_banner.rs` does the same (`CLICKED`).
- **Fork:** look pressed while pressed, as other buttons do.

### An inline banner hides links that have room

- **IntelliJ:** with more than three links, `InlineBannerBase.DropDownActionLayout` shows two and puts the others into "More", however wide
  the banner is. Buttons never go into it, and are cut off where they don't fit.
- **Jolt:** `inline_banner.rs` does the same (`arrange`).
- **Fork:** show as many as fit, and put buttons that don't into the menu too.

### A swipe that interrupts another jumps back

- **IntelliJ:** `JBCardLayout.swipe` first ends a running swipe (`stopSwipeIfNeeded`): the card that came in vanishes and the one that went
  out is back at its place, from where it slides out again. Whoever waited for the first swipe to end never hears of it. Pressing Next
  twice in a wizard brings the first step back for a moment.
- **Jolt:** `sliding_panel.rs` does the same (`SlidingPanel::stop`).
- **Fork:** go on from where the cards are, and tell the first one that it was interrupted.

### A selected line break shows as one pixel

- **IntelliJ:** Swing's text areas mark each row up to its text's end and the caret after it, so that an empty line in a selection is a
  line one pixel wide, and a line break selected on its own doesn't show at all.
- **Jolt:** `TextField`'s painting does the same.
- **Fork:** mark the room for a line break, as the editor does.

### A slider's numbers are in macOS's old font

- **IntelliJ:** the interface's fonts replace the look and feel's for a list of components that leaves out sliders, so `Slider.font` is
  still Lucida Grande at 11 on macOS, and the numbers beside the ticks are drawn in it. Texts of its own are in the interface's font.
- **Jolt:** `Slider::label_font` does the same on macOS, and takes the interface's small font elsewhere.
- **Fork:** take the interface's small font everywhere.

### The spinner turns into another one while it fades out

- **IntelliJ:** once the loading is over, `LoadingDecorator` stops the spinner, which then shows an older drawing
  (`AllIcons.Process.Big.Step_passive`: square bars of one gray), and fades that out.
- **Jolt:** `loading_decorator.rs` does the same.
- **Fork:** fade out the bars as they last were.

### A disabled main toolbar button only grays its text

- **IntelliJ:** `ToolbarComboButtonUI` and `ToolbarSplitButtonUI` paint a disabled button's icons and chevron as ever, and only its text
  gray. In one narrower than its shortest text, the chevron is painted over the text.
- **Jolt:** `toolbar_combo.rs` does the same.
- **Fork:** gray the icons and the chevron too, and leave the chevron its room.

### HTML in the main toolbar's wide buttons

- **IntelliJ:** a button with an HTML text (`AbstractToolbarComboUI.drawText`) measures it in the regular font, so a bold word runs into
  the chevron. One that is too narrow isn't cut with dots: its text is wrapped, and shows the lower half of one line and the upper half
  of the next. To find the width it wraps to, the source with its tags is cut. A disabled one is a lighter or darker gray than others
  (`textInactiveText`).
- **Jolt:** `toolbar_combo.rs` does the same.
- **Fork:** measure the text as it is drawn, cut it with dots, and give disabled ones one gray.

### The main toolbar runs out of a narrow window

- **IntelliJ:** below about 630 the toolbar's right part is wider than what is left, and the search and settings buttons are cut off
  (`HorizontalLayout` in `MainToolbar`), with no other way to them in the window.
- **Jolt:** the same (`crates/jolt-workbench/src/main_toolbar.rs`).
- **Fork:** move what doesn't fit into a menu.

### An update can go unnoticed for a day

- **IntelliJ:** a start looks for updates only if the last check is a day old (`UpdateCheckerService.scheduleFirstCheck`). The
  update found by that check isn't remembered, so after a restart its button is gone until the next one.
- **Jolt:** the same for stable versions (`first_check_in` in `crates/jolt-workbench/src/app_update.rs`); canary looks at each start.
- **Fork:** keep the update that was found and show its button at once.

### The islands' outline is soft

- **IntelliJ:** a line a pixel wide is centered on a device pixel, so at 2x it covers half of the device pixels beside it, one of
  them outside of the panel (`IslandsUICustomization.paintIslandBorder`).
- **Jolt:** the same (`line_coverage` in `crates/jolt-workbench/src/island.rs`).
- **Fork:** put the line on whole device pixels inside the panel.

### Message dialogs' close button is off its own center

- **IntelliJ:** outside macOS the button is 22 wide, but its icon of 16 is painted at its corner instead of the middle, which
  shows once the pointer is over it (`InplaceButton.paintComponent`, sized by `AlertDialog`). The new themes have no color for
  that, so there nothing shows.
- **Jolt:** the same (`crates/jolt-ui/src/alert_dialog.rs`).
- **Fork:** center the icon.

### Linux windows have two kinds of title bar

- **IntelliJ:** the project's window draws its own buttons, dialogs and floating windows have the window manager's title bar
  (`CustomWindowHeaderUtil.hideNativeLinuxTitle`, `isCustomDecorationActive`). Only two icon sets are there, GNOME's and KDE's,
  whatever theme the desktop has.
- **Jolt:** the same (`crates/jolt-ui/src/window_header.rs`), but dialogs draw their own where the window manager has none.
- **Fork:** the same header everywhere, with the desktop theme's icons.

### The app's icon in a window's header is larger than IntelliJ's

- **IntelliJ:** 16 px (`CustomHeader`, `loadSmallApplicationIcon`).
- **Jolt:** already different: 24 px, in the middle of the same room, so nothing else moves. The logo has seven lines, which
  are only a pixel high in 16 px (`crates/jolt-ui/src/window_header.rs`).

### A color field cuts off the digits of a color with opacity

- **IntelliJ:** `ColorPanel`'s field is nine characters wide, but the width leaves out the field's margins (9 and 6). Six digits
  fit, eight don't: the first one and a half are scrolled out of view. The color picker's Hex field, 67 wide beside the
  opacity, shows even fewer.
- **Jolt:** the same (`color_panel.rs`, `color_picker/layout.rs`).
- **Fork:** add the margins to the width, and give the picker's Hex field the room of eight digits.

### Small oddities of the color dialog

- **IntelliJ:** (`ColorPicker`)
  - The brightness slider's hint says 0 for the brightest color and 255 for black.
  - A color made black, or gray, loses its hue and saturation: the point on the wheel jumps to the middle and doesn't come back as
    the color gets brighter.
  - The opacity slider stays where it is when a color with another opacity is chosen from those chosen before.
  - A press beside those colors counts for the first or the last column.
  - It adds a chosen color at the end of that list, where the color picker, which shares the list, adds it at the start.
- **Jolt:** the same (`crates/jolt-ui/src/color_chooser.rs`).
- **Fork:** open the color picker everywhere, as a dialog where there is no room beside the field, and drop this one. Both keep the hue
  and the saturation of a color that loses them.

### The names of colors to choose from are hidden

- **IntelliJ:** `ColorSelectionComponent` draws the names in the buttons' own colors, so that only the chosen one's and the one's under
  the mouse can be read. "Custom" stays chosen when its picker closes without a color, and is white then.
- **Jolt:** the same (`crates/jolt-ui/src/color_selection.rs`).
- **Fork:** show all names, and go back to the color before when nothing is picked.

### Pressing a selected button shows nothing

- **IntelliJ:** a toolbar button that is on has the look of one held down (`ActionButton.getPopState` gives `PUSHED` for both), so
  neither the mouse over it nor pressing it changes anything. The tool window buttons are the same while their tool window shows
  (`SquareStripeButtonLook.getState`). Only the options in search fields react, with
  `SearchOption.selectedHoveredBackground` and `selectedPressedBackground` (`FieldInplaceActionButtonLook`). Ordinary buttons
  (`DarculaButtonUI`) have no pressed look at all.
- **Jolt:** the same (`action_button.rs`, `workbench/stripes.rs`, `button.rs`).
- **Fork:** a selected button gets a little stronger under the mouse and stronger again while pressed, and an ordinary button's fill
  gets a little darker while pressed. The shades come from the theme's own colors, so that every theme has them.
  `ActionButton::selected_states` takes such a pair already.

### A narrow field's error message seems to belong to its neighbor

- **IntelliJ:** the message about a wrong value starts 40 pixels in from the field's left edge, however wide the field is
  (`ComponentValidator.showPopup`). Over a number field, 80 wide or less, it starts at the middle or past the end, and hangs over
  what is to the right.
- **Jolt:** the same (`validation_popup.rs`), except for the New File popup's, which is level with the field in IntelliJ too.
- **Fork:** level with the field's left edge everywhere (`ValidationTooltip::at_left`).

### A wrong path in a field with a button has no red outline

- **IntelliJ:** in the "Patch File Settings" dialog a warning draws an orange outline around the field, but an error none, because its
  message is given to the component around the field and its button, which draws no outline
  (`CreatePatchConfigurationPanel.validateFileName`). Only the popup tells, while the field has the focus.
- **Jolt:** the same (`create_patch.rs`).
- **Fork:** the red outline of other wrong fields.

### The name of a file that won't be written can block a dialog

- **IntelliJ:** with "To clipboard" chosen, the "Patch File Settings" dialog's OK button stays disabled while the disabled file field has
  no valid name, and nothing says why (`CreatePatchConfigurationPanel.isOkToExecute`).
- **Jolt:** the same (`PatchSettings::is_valid`).
- **Fork:** only what is used is checked.

### A spinner's arrows don't react

- **IntelliJ:** the arrows look the same under the mouse, while held down, and when the number is at the end of its range and can't
  go further (`DarculaSpinnerUI.paintArrowButton` only asks whether the spinner is enabled).
- **Jolt:** the same (`spinner.rs`).
- **Fork:** the half under the mouse gets the hover background of a toolbar button, and its pressed one while held down. The arrow
  that can't go further is drawn as a disabled one.

### Nothing shows while the file dialog opens

- **IntelliJ:** the "..." button of a path field has no pressed look, as other ordinary buttons (`DarculaButtonUI`), and nothing
  shows until the system's dialog does.
- **Jolt:** the same (`browse_field::browse`, `button.rs`). On macOS the system takes 0.5 to 0.9 seconds to make the first dialog
  after a start and about 0.2 for later ones, with or without Jolt around it, and the program stands still meanwhile
  (`NSOpenPanel`).
- **Fork:** the button looks pressed from the press until the dialog shows. See also "Pressing a selected button shows nothing".

### The calendar's arrows are black in dark themes

- **IntelliJ:** the buttons that go a month or a year back and forth show microba's pictures (`ClassicCalendarPanel`, `back-16.png`
  and the others), pure black in every theme, so they hardly show on a dark one. The row of the weekdays has its dark blue
  (`activeCaption`) in light themes too.
- **Jolt:** the same (`calendar_pane.rs`).
- **Fork:** draw the arrows as SVG icons in the theme's icon color, which also makes them sharp (see "Raster icons scaled up by
  repeating pixels"), and give the weekdays the calendar's own background.

### The calendar doesn't show well what has the focus

- **IntelliJ:** the days' frame while they have the focus is `TabbedPane.focus`, which the Islands themes don't set. On macOS it is
  then the system's color of texts, white while macOS is dark, so the frame can't be seen in a light theme there. The today and
  none buttons don't show the focus at all (`AuxPanel` turns their borders off).
- **Jolt:** the same (`calendar_pane.rs`, `system_focus_color`).
- **Fork:** the theme's focus color around the days, and around today and none.

### A balloon stays where it opened when what it points at scrolls away

- **IntelliJ:** a balloon shown at a point of a component keeps that point of the window: `RelativePoint` turns it into one of the
  root pane as soon as it is made, so `PositionTracker.Static` has nothing to follow. Scrolling neither moves nor hides the balloon,
  and its pointer ends up at another row. Only a balloon with a tracker of its own follows its component.
- **Jolt:** the same (`label_balloon.rs`), as for a postfix template that can't be duplicated, whose row is in a tree that scrolls.
  A tool window's balloon asks for its place each time it is drawn (`BalloonTarget`).
- **Fork:** the balloon follows what it points at, and goes once that is scrolled out of view.

### The close button of an editor's banner has no hover look

- **IntelliJ:** under the mouse only the cursor changes, to a hand, and the "Close" tooltip comes. `EditorNotificationPanel.setCloseAction`
  gives `InplaceButton` one icon for both states, and that class paints no background (`paintHover` is empty). The same button on an
  `InlineBanner` and on a notification has a hover background.
- **Jolt:** the same (`editor_notification_panel.rs`).
- **Fork:** the hover and pressed backgrounds of `InlineBanner`'s buttons (`JBUI.CurrentTheme.InlineBanner`).

### Links in an empty component's text don't react

- **IntelliJ:** under the mouse only the cursor changes, to a hand (`StatusText`'s mouse listener): the link is a colored piece of a
  `SimpleColoredComponent`. A `HyperlinkLabel`, such as a banner's link in the same color, is underlined.
- **Jolt:** the same (`status_text.rs`).
- **Fork:** underline the link under the mouse everywhere.

### A notification's buttons go while its menu is open

- **IntelliJ:** the ⋮ and close buttons show while the mouse is over the balloon's place on the screen (`BalloonImpl.isInside`), so they
  stay on the part of the ⋮ menu that covers the balloon and go on the rest of it. The ⋮ button doesn't look pressed meanwhile.
- **Jolt:** the same (`NotificationBalloons::mouse_moved` in `notification_balloon.rs`).
- **Fork:** the buttons stay as long as the menu is open, with the ⋮ button looking pressed.

### Tabs don't show the focus, nor that one can't be chosen

- **IntelliJ:** a tabbed pane with the focus looks like one without it, though the arrow keys work in it: `DarculaTabbedPaneUI` leaves the
  painting to `IslandsUICustomization.paintTab`, which isn't told of the focus. A tab switched off by `setEnabledAt` keeps the color of the
  others, as `JBTabbedPane` puts a label of its own into each tab, and it even gets the hover background.
- **Jolt:** the same (`tabbed_pane.rs`).
- **Fork:** a focus ring around the selected tab's pill, and the disabled text color without a hover background for a tab that is off.

### A toolbar on tabs hangs lower than they do

- **IntelliJ:** the toolbar that a tab brings into the row of its tabs (`TabInfo.setActions`) is as high as the row, 28 points, though it
  needs 34. `AutoLayoutStrategy` still starts its buttons below the inset, so their icons are 2 points lower than the tabs' and the last
  point of a hovered button is cut off. The arrow for the buttons that don't fit is centered, 3 points above the others.
- **Jolt:** the same, in every toolbar without the height for its insets (`action_toolbar.rs`).
- **Fork:** center the buttons in the row.

### Tabs with another beside the one that went

- **IntelliJ:** instead of the selected tab, once it is removed or disabled, the nearest one is selected. Once it is hidden, the first one is
  (`JBTabsImpl.updateHiding` looks for the nearest after the tab is gone), without its toolbar, and nobody is told.
- **Jolt:** the first one too, but with its toolbar, and the owner is told (`JbTabs::update_tab`).
- **Fork:** the nearest one.

### The line of tabs at a side is under the first one

- **IntelliJ:** `JBDefaultTabsBorder` draws the line that separates tabs from the content at the first tab's bottom, also in a column of
  tabs, where it goes between the first and the second one and nothing separates the column from the content. With tabs below the content
  the line is at the very bottom, under them.
- **Jolt:** the same (`Places::line` in `jb_tabs/arrange.rs`).
- **Fork:** a line between the tabs and the content.

### The names of scrolled tabs are in the wrong place

- **IntelliJ:** in a tabbed pane with one scrolling row (`SCROLL_TAB_LAYOUT`), the tabs' labels are moved by the scrolled distance twice:
  `DarculaTabbedPaneUI.getTabBounds` takes it off the place of a tab, and the labels are inside the part that scrolls. So once it has
  scrolled, a name is beside its tab, or nowhere. Set before the tabs are added, the policy shows no names at all.
- **Jolt:** the names stay in their tabs (`tabbed_pane.rs`). In the part of the strip under the button for the hidden tabs, the line to the
  page is missing as in IntelliJ, and with the tabs below or at the right of the page the line is on the far side of them.
- **Fork:** the line beside the page, all along.

### A search field's history goes back from the oldest, and its icon doesn't look clickable

- **IntelliJ:** ⌥↑ in a `SearchTextField` shows the oldest of the remembered searches first (`showPrevHistoryItem`, whose index starts at
  0 and goes down), then the ones after it up to the last. It keeps its place when another text is typed. The icon opens the list, but
  has the text cursor and no hover look; without any history a press on it does nothing, and ⌥↓ opens an empty list.
- **Jolt:** the same (`search_history.rs`).
- **Fork:** the last search first, starting over after typing; the hand and a hover look over the icon, and no arrow without a history.

### The line for older notifications can name the wrong kind

- **IntelliJ:** three notifications show at once, and older ones are folded into a line such as "1 more notification". When a suggestion
  arrives as the fourth, the oldest notification gives way, but the line says "1 more suggestion": the text is made for the kind that
  arrived (`ActionCenterBalloonLayout.createCollapsedData`). The line opens the Notifications tool window and closes the balloons.
- **Jolt:** the same text (`notification_balloon.rs`, `fold_for`).
- **Fork:** name the kind that was folded; a click that unfolds them in place.

### A divider's double click needs its one pixel line

- **IntelliJ:** a double click on a divider puts it in the middle, but only on the line, which is one pixel wide. The five pixels at
  each side of it, where the resize cursor shows and a drag starts, take no clicks (`OnePixelDivider.MyMouseAdapter` has no
  `mouseClicked`). Two tool windows that share an area have no line in the Islands themes, so nothing takes the double click there.
- **Jolt:** the same (`splitter.rs`, `DividerZone`; `docked_areas.rs`).
- **Fork:** take the double click wherever the resize cursor shows.

### A collapsible group can't be left alone once it is pressed

- **IntelliJ:** a group's title opens or closes it when the button is let go, also after the mouse was moved away from it, with any
  button (`CollapsibleTitledSeparatorImpl`, `mouseReleased`).
- **Jolt:** the same (`titled_separator.rs`).
- **Fork:** only the left button, let go over the title, as buttons and links work.

### Two long actions of a notification don't fit beside each other

- **IntelliJ:** when the button and the link of a suggestion are both too long, each gets half of the width. The gap between them isn't
  counted, so the link reaches 16 pixels past the end of its panel, which cuts off its "..."
  (`NotificationsManagerImpl.CenteredLayoutWithActions`, `checkActionWidth`).
- **Jolt:** the same (`notification_balloon.rs`, `layout`).
- **Fork:** take the gap off before halving, or put the actions below each other.

### A held letter doesn't repeat on macOS

- **IntelliJ:** a letter that is held down shows macOS's menu of accents and doesn't repeat, as in every Mac application. The editor has
  code of its own for it (`EditorImpl.replaceInputMethodText`, `ide.mac.pressAndHold.workaround`).
- **Jolt:** the same, as macOS does it.
- **Fork:** a setting that lets held letters repeat, for Jolt alone (`ApplePressAndHoldEnabled` in its own defaults).

### A middle click and ⇧-click on a tool window's header hide different things

- **IntelliJ:** on the empty part of a header ⇧-click hides every tool window on that side, but a middle click only this one: the header
  spares the others while Alt is held (`ToolWindowHeader`), and Java reports the middle button as Alt (`BUTTON2_MASK` is `ALT_MASK`).
  On the title and the tabs both hide or close just that. Nothing says that either does something. A tab that was pressed closes as the
  button is let go, even after the mouse has left it (`ToolWindowContentUi.initMouseListeners`).
- **Jolt:** the same (`window_actions.rs`, `hides_side`; `press.rs`, `Releases`).
- **Fork:** the same for both buttons everywhere on the header, the whole side with a modifier only; no closing once the mouse has left.

### Texts that can be copied treat their selection in three ways

- **IntelliJ:** once something else has the focus, a copyable label gives its selection up (`JBLabel.setCopyable`), the text of a
  banner, a notification or a message dialog hides it until the focus is back (`JEditorPane`), and a text pane of
  `Messages.configureMessagePaneUi` keeps it in gray on macOS (`JTextPane` with the system's look). Links lose their color in the
  selection in the first two only. The cursor is the arrow in all of them, so nothing tells that the text can be selected.
- **Jolt:** the same (`selectable_text.rs`, `SelectableKind`).
- **Fork:** one way for all: a gray selection without the focus, and the text cursor over the text.

### Tab reaches a search field's options only after both fields

- **IntelliJ:** Tab goes from the search field to the replace field, then to the options of both (`SearchReplaceComponent`,
  `FindPopupPanel`: `focusOrder`), not in the order they are seen in. The toolbar's buttons beside them can't be reached with it at
  all, and Enter does nothing on an option in the find bar while it opens the results in Find in Files.
- **Jolt:** the same (`search_bar.rs`, `traverse_focus`; `find_files.rs`, `focus_order`).
- **Fork:** the order of the layout, with the previous, next, filter and more buttons in it.

### Tab is caught in a table

- **IntelliJ:** Tab goes from cell to cell and round again, also where no cell can be edited; only ⌃Tab leaves
  (`BasicTableUI`, `JBTable`). Some tables give Tab back one by one (`JBTable.resetDefaultFocusTraversalKeys`).
- **Jolt:** `table.rs` (`cell_key`, `TableLook::tab_in_cells`).
- **Fork:** let Tab leave a table without cells to edit.

### Escape in a speed search changes the selection

- **IntelliJ:** Escape looks for the empty text once more (`SpeedSearchBase`), so that a list or a table with several selected rows
  keeps one, and one without a selection gets its first row selected.
- **Jolt:** `speed_search/host.rs` (`cancel_search`).
- **Fork:** close the popup and leave the selection.

### Option with a letter presses buttons on macOS

- **IntelliJ:** Alt with a letter presses a control of the window on macOS too (`MnemonicWrapper`, `IdeKeyEventDispatcher.hasMnemonicInWindow`),
  though Option with a letter types a character there. With the commit tool window open, Option+P, which types "π", is Commit and Push….
- **Jolt:** the same (`mnemonic.rs`).
- **Fork:** ⌃⌥ alone on macOS, and Option only where nothing can be typed.

### The line under a check box's letter is off the letter

- **IntelliJ:** check boxes, radio buttons and labels don't set up their graphics (`UISettings.setupAntialiasing`), so the line's place
  comes from letters of whole pixels, though the text is drawn with fractional ones. Under the "b" of "Open results in new tab" it is
  5 pixels too far right. Buttons are right.
- **Jolt:** the same (`label_line` in `mnemonic.rs`).
- **Fork:** measure them as buttons do.

### Home and End leave the line in texts that can't be edited

- **IntelliJ:** Home, End, ⌘← and ⌘→ go to the start and end of the whole text in message dialogs, banners, notifications and
  documentation: to their actions a line of an HTML document is an element under its root, which is the body
  (`TextComponentDocument.getLineEndOffset`).
- **Jolt:** the same (`selectable_text.rs`, `perform`), also in messages that are plain text, where IntelliJ keeps to the paragraph.
- **Fork:** go to the start and end of the line, as in a text field.

### Links in a text are hard to reach with the keys

- **IntelliJ:** in a text that can be copied, such as a notification's, ⌘T goes to the next link, ⇧⌘T to the one before, and ⌘Space
  follows it (Ctrl elsewhere), which are Swing's own keys (`HTMLEditorKit`'s link actions). Nothing tells of them, in a project under
  version control ⌘T updates the project instead, and macOS has ⌘Space for its search. The frame around the link stays when the caret
  goes on and when something else has the focus. Links that aren't addresses of the web can't be followed this way.
- **Jolt:** the same (`on_key_down` in `crates/jolt-ui/src/selectable_text.rs`), but every link can be followed.
- **Fork:** go through links with Tab, as in documentation, and follow them with Enter.

### The outline of a link in documentation goes around other text

- **IntelliJ:** a link chosen by Tab gets one rectangle, which for a link over two lines goes around both lines whole
  (`DocumentationLinkHighlightPainter`, `CompositeView.modelToView`). Beside inline code it begins or ends a few pixels off
  (`InlineViewEx.modelToView`). It is one pixel of dots in the selection's pale color, which can hardly be seen.
- **Jolt:** the same (`place_links` and `outline` in `documentation_pane.rs`).
- **Fork:** a focus ring around each part of the link.

### Highlighted inline code can stick out of its line

- **IntelliJ:** with "Basic syntax highlighting of inline code" set to "With keywords highlighted", each color is a view of its own. One in
  the middle has no padding while the line is filled, but gets it once the line ends with it, so that the box can go up to 5 px past the
  text's right edge (`InlineViewEx.updatePaddingsAndMargins`). Code in two elements with nothing between them shares a box.
- **Jolt:** the same (`counted` and `shares` in `crates/jolt-ui/src/wrapped_text.rs`).
- **Fork:** measure lines with the padding that they get.

### Extending the selection where one row can be selected

- **IntelliJ:** in a tree where one row can be selected, ⇧Down leaves the selection where it is and moves only the lead, which can't be
  seen; ⇧Up moves the selection. The next Down goes on from the lead (`TreeAction.select`). In such a table ⌘A selects the last row
  and keeps the lead (`JTable.selectAll`), so Down then goes on from the row selected before.
- **Jolt:** the same (`go_to` in `tree.rs`, `table_key` in `table.rs`).
- **Fork:** the keys with ⇧ move the selection, as in lists; ⌘A does nothing.

### Only the first of several folders opens from the Finder

- **IntelliJ:** of folders dropped on its icon in the Dock, or opened with it in the Finder, only the first opens, and files among them
  are left out (`ProjectUtil.openOrImportFilesAsync` ends with the first project). Files go to the project last used, not to the one
  they are in, which is where the command line opens them.
- **Jolt:** the same for folders (`plan` in `crates/jolt-workbench/src/external_files.rs`). Files go to the project they are in, or to
  the scratch files.
- **Fork:** every folder opens, and the files among them too.

### Rows with a next step look as if they had none

- **IntelliJ:** a row of a list popup that can be chosen and also has a next step has no arrow; only while it is selected does a "⋮" button
  show that there is more. `NonActionsPopupInlineSupport` means to leave the button out in popups that open their steps on hover, but
  `ListPopupImpl` never answers `isShowSubmenuOnHover()`, so it is there too, beside the step that opens by itself.
- **Jolt:** the same (`ListItem::with_step` in `crates/jolt-ui/src/list_popup.rs`).
- **Fork:** the arrow on every row with a next step, where a click on it opens the step.

### The message at a wrong field closes though the mouse came back

- **IntelliJ:** a message with links stays for 150 ms after the mouse or the focus has left its field, for the mouse to reach it. Coming
  back to the field in that time doesn't stop the timer, so the message closes and shows again only once the field is left and entered
  once more (`ComponentValidator.hidePopup`).
- **Jolt:** the same (`ValidationTooltip::stays` in `crates/jolt-ui/src/validation_popup.rs`).
- **Fork:** coming back stops the timer.

### The pipette picks a slightly different color, and needs a permission on macOS

- **IntelliJ:** the pipette's window lies under the pointer with 5% of a color of its own (`GraphicalColorPipette`), and `Robot` captures it
  along with the screen, so the color picked is a little off. On macOS, reading the screen needs the permission for screen recording. The
  color counts 150 ms after the pointer has come to it, so an option's sample follows it with a delay.
  The color dialog has another pipette (`DefaultColorPipette`): the pixel it picks is two to the right of the pointer and two below, a
  color counts after 300 ms, and its picture was meant to be round but is a square.
- **Jolt:** the window is empty, so the color is the screen's (`pipette.rs`). The rest is the same, in both pipettes (`Look`).
- **Fork:** one pipette for both, which picks the pixel under the pointer; `NSColorSampler`, the system's own, which needs no permission;
  arrow keys that move the pointer by a pixel.

## Changed already

Where Jolt is meant to differ from IntelliJ today.

### Square windows on Linux

- **IntelliJ:** its windows have square corners on Linux, where a window that draws its own title bar also has to round itself. The Java
  runtime does so for popups on Wayland and for the title bar it draws for dialogs there, not for a project's window.
- **Jolt:** windows that draw their own title bar are as round as those of GNOME's own programs: libadwaita's `--window-radius`, 15 pixels, and square while
  maximized, in full screen or tiled (`corner_radius` in `crates/jolt-ui/src/window_header.rs`).

### The line around windows on Linux

- **IntelliJ:** a window that draws its own title bar has a line around it in nearly the same grey in every theme: `Window.undecorated.border`,
  `#5A5D63` in the dark ones and `#5A5D6B` in the light ones. In a dark theme that is a light line around a dark window.
- **Jolt:** the line has the color of a popup's border in the theme (`Popup.borderColor`), so windows and popups have the same edge
  (`border` in `crates/jolt-ui/src/window_header.rs`).

### The menu bar in full screen covers the toolbar

- **IntelliJ:** in full screen on Windows and Linux the menu bar unfolds over the toolbar, so the mouse on its way to a button at the top edge
  covers that button (`FloatingMenuBarFlavor`, `IdeRootPane.CustomHeaderRootLayout`). It folds as soon as a menu closes, even with the mouse
  still over it. The clock has seven-segment digits of its own, and the button's icon is drawn in code, unlike any other icon. On Windows a
  row under the names stays empty, as the border takes its room but isn't painted (`IdeJMenuBar.getBorder`).
- **Jolt:** the same (`crates/jolt-ui/src/floating_menu_bar.rs`).
- **Fork:** keep the menu's button in the toolbar in full screen too, and show the time in the UI's font if at all.

### Small oddities on the plugin pages

- **IntelliJ:**
  - `InstallButton` sets colors for a button with the focus (`JButton.focusedBackgroundColor` and others), and the theme has a key for
    one of them, but `DarculaButtonUI` never reads them.
  - The pill of a `CountComponent` has room for two digits. Three touch its sides and four stick out of it. An opaque one, for a selected
    row, paints its background over the pill.
  - The stars of a rating (`RatesPanel`) show quarters: 0.9 is a whole star, and a rating below 0.1 more than a whole number has
    none. They keep the blue of an older theme.
- **Jolt:** the same (`plugin_button.rs`, `count.rs`, `rating.rs` in `crates/jolt-ui/src`), without the opaque count.
- **Fork:** let the pill grow with its number, fill the last star by its exact part, in a color of the theme.

### The list of kinds opens at its top

- **IntelliJ:** the popup for a new item chooses the kind that was used last, but doesn't scroll to it (`CreateWithTemplatesDialogPanel`
  sets the list's selection before it shows). With more than eight kinds the chosen one may be out of sight. The two lists also look
  different: the kinds are round in the popup's color, the suggested folders square in the color of lists.
- **Jolt:** the same (`input_popup.rs` in `crates/jolt-ui/src`).
- **Fork:** scroll to the chosen kind, and draw both lists as other popups draw theirs.

### The group's name over the Settings tree can't be pressed

- **IntelliJ:** the name of the group that stays at the top of the scrolled Settings tree is only painted there (`SettingsTreeView`'s
  `GradientViewport.getHeader`): the mouse reaches the rows behind it, which can't be seen. A press on it chooses one of those.
- **Jolt:** the same (`group_header` in `crates/jolt-settings/src/dialog.rs`, `Tree::set_header`).
- **Fork:** let a press on the name go to the group, as the editor's sticky lines do.

### A pane under a header also ends early

- **IntelliJ:** below a header of its own a pane's fading bottom starts as far above the pane's end as the header is high
  (`GradientViewport.paintGradient` takes `y1` from the bottom too). Nothing in IntelliJ has both.
- **Jolt:** the same (`GradientEdges::paint` in `crates/jolt-ui/src/gradient_viewport.rs`).
- **Fork:** let the bottom fade at the bottom.

### Small labels that mark their text go by eye

- **IntelliJ:**
  - The wavy line of a label with an error (`ErrorLabel`) is drawn without antialiasing, goes on past the text's end, and is a pixel
    off the text in a label that has it in the middle.
  - The turning icon of a text that is still loading (`SimpleColoredComponentWithProgress`) takes no room: in a hint as wide as the text
    it lies over its last letters.
  - A `HoverHyperlinkLabel` has a blue of its own, not the theme's link color.
- **Jolt:** the same (`error_label.rs`, `text_with_progress.rs` and `LinkLabel::blue` in `crates/jolt-ui/src`).
- **Fork:** use the editor's wave under exactly the text, give the icon its room, and drop the extra kind of link.

### Lists with a page for each item

- **IntelliJ** (`MasterDetailsComponent`, `NamedConfigurable`, `Banner`):
  - A renamed item stays where it was, though the list is in the order of the names. The next one added may then go to a wrong place.
  - The name of another item is accepted while it is typed; only Apply says that there are two. An empty one isn't taken, but the field
    keeps showing it.
  - The banner is as high as its last word, so the larger arrows between the words don't fit.
- **Jolt:** the same (`crates/jolt-ui/src/master_details.rs`, `named_page.rs`, `details_component.rs`).
- **Fork:** move an item once its name is entered, and say at the field that a name is taken.

### The editor's actions in text fields

- **IntelliJ** (`TextComponentEditorImpl`, `EditorActionUtil.moveCaretToLineStart`, `DeleteLineAction`):
  - Home in an empty line of a text area goes to the indentation of the line above, as in an editor. A text area has no space past a
    line's end, so the caret lands in the next line.
  - Delete Line keeps the caret's column, and in a line shorter than that the caret lands in the next one.
  - After Select All the caret stays at the start if it was there, and else goes to the end.
  - Shrink Selection does nothing after Extend Selection, which works.
- **Jolt:** the same (`crates/jolt-ui/src/text_moves.rs`, `text_field.rs`).
- **Fork:** keep the caret within the line, and shrink the selection as in editors.

### Keys and what is selected in text fields

- **IntelliJ** (`DarculaUIUtil.getPatchedNextVisualPositionFrom`, `DefaultEditorKit`):
  - → goes to the end of a selection only from its start, ← to its start only from its end. After selecting with ⇧→ another → goes one
    character past the selection's end, where every macOS field stops at the end. Texts that can only be selected don't have even that.
  - ⌥→ at the text's end and ⌥← at its start leave the text selected, where the other keys take the selection away.
  - A word deleted by a key of the input map goes from the selection's start, and what was selected stays selected.
- **Jolt:** the same (`crates/jolt-ui/src/text_moves.rs`).
- **Fork:** stop at the selection's end, always take the selection away, and delete what is selected.

### The titled line over a part that folds away

- **IntelliJ** (`SplitterWithSecondHideable`, `AbstractTitledSeparatorWithIcon`):
  - Dragged by the thin line, the divider jumps up by the line's distance from its top, as the mouse's place in the line is taken for one
    in the divider.
  - Any mouse button folds the part, also when it is let go elsewhere. The keyboard can't.
  - Its height is taken from the last layout, so it takes a few layouts to get to it.
  - Making one sets the color of all separators made later to the current theme's, until a restart.
  - One that is folded from the start can be dragged, which shows an empty part.
- **Jolt:** the first two (`crates/jolt-ui/src/folding_splitter.rs`).
- **Fork:** the title as a button with the focus, a click only where it is let go, and a drag that keeps the mouse where it took the line.

### Up gets stuck in the filtered branches popup

- **IntelliJ** (`GitBranchesTreeUtil.selectPrev`): while the popup is filtered, Up goes from branch to branch. From the first one it goes
  to the folder that it is in, and from there to the last branch in that folder. So where the first branch is in a folder, Up never gets
  to the actions above, which only Home does.
- **Jolt:** the same (`crates/jolt-ui/src/tree.rs`, `step_to_leaf`).
- **Fork:** go from the first branch to the last action.

### Marks in scroll bars are hard to hit

- **IntelliJ** (`Updater.findErrorStripeIndex`): the row for the mouse's place is worked out from its share of the bar's height, for that
  pixel and three around it, not from where the marks are drawn. In a long tree several rows share a pixel and only some of them are
  looked at, so over many marks there is no hand and a click does nothing, or leads to another row.
- **Jolt:** the same (`crates/jolt-ui/src/error_stripe.rs`, `marked_at`).
- **Fork:** take the mark that is drawn under the mouse, or the closest one within a few pixels, as the editor's bar does.

### Rating stars with the keyboard

- **IntelliJ** (`RatingComponent`): Tab goes from star to star, so it takes five presses to get past them, and what shows as chosen stays
  as it was until Enter. The gap before a star belongs to the star after it, but for the 5 points at the left. The hand doesn't show over
  the stars.
- **Jolt:** the same (`crates/jolt-ui/src/rating_field.rs`).
- **Fork:** one stop for Tab, and arrows and digits that give the stars at once, as radio buttons do.

### The Presentation Assistant's popups

- **IntelliJ** (`ActionInfoPopupGroup`, `ShortcutPresenter`): another action while the mouse is over the popups hides their button and lets
  them fade under the mouse. An action that opens a modal dialog is named only after that dialog has closed. A drag always leaves them where
  they were dropped, never centered again. On macOS the shortcuts of the Windows keymap are written half with the signs of macOS
  ("Ctrl+↓", "Ctrl+⌨ +").
- **Jolt:** the same (`crates/jolt-ui/src/action_info_popup.rs`, `crates/jolt-workbench/src/presentation_assistant.rs`,
  `shortcut_text_on` in `crates/jolt-ui/src/keymap_text.rs`).
- **Fork:** stay while the mouse is over them; show over the dialog at once; snap to the centered positions while dragging; write each
  shortcut as its system does.

### Customizing a toolbar

- **IntelliJ** (`CustomizableActionsPanel`, `AddActionDialog`): a toolbar can only be changed in a dialog with a tree. Nothing is selected
  after Remove, so the next one needs the mouse again. An action without an icon that is added gets the default icon as one that was chosen,
  which every menu shows from then on. The tree lists what the toolbar never shows here, and names some of it by its id
  ("ExecutionTargetsToolbarGroup"). The changes are remembered by places and by names in the language of the app.
- **Jolt:** the same (`crates/jolt-settings/src/customize_toolbar`, `crates/jolt-actions/src/customization.rs`).
- **Fork:** move, add and remove buttons in the toolbar itself; select the next row after Remove; keep the default icon to the toolbar;
  remember the changes by ids.

### The place of the text in a terminal

- **IntelliJ** (`TerminalOutputScrollingModelImpl.lastScrollYFloor`): once the text has scrolled, it doesn't scroll back when lines disappear
  or the last ones get shorter, so there can be empty space below the prompt. The space above the first line and below the last one scrolls
  with the text.
- **Jolt:** the same (`crates/jolt-workbench/src/terminal/scrolling.rs`), except after the height changed.
- **Fork:** keep the last line at the bottom while there are more lines than fit, as most terminals do.

### Shortcuts in a terminal

- **IntelliJ** (`TerminalEventDispatcher`, "Override IDE shortcuts"): a fixed list of actions keeps its shortcuts in a terminal, and the
  shell gets every other key. What is on the list can't be seen or changed in the settings.
- **Jolt:** the same (`ALLOWED` in `crates/jolt-workbench/src/terminal/keys.rs`).
- **Fork:** a check box in the keymap for each action that works in terminals.

### Exit codes of commands in bash

- **IntelliJ** (`command-block-support-reworked.bash`): its function for the end of a command is added after the user's `PROMPT_COMMAND`, so
  it reports the exit code of the last command in there. A failed command has no red mark then.
- **Jolt:** fixed: `__jolt_save_exit_code` in `crates/jolt-worker/shell/bash/blocks.bash` runs first and stores the exit code.

### Initial zoom of small pictures

- **IntelliJ** uses the ceiling of the mean of the width and height ratios to 128 pixels when both dimensions are
  below 128 (`images/src/org/intellij/images/options/ZoomOptions.java`, `getSmartZoomFactor`). A narrow icon can
  outgrow the viewport and a tiny one can start above the 32× limit for Zoom In.
- **Jolt** follows that calculation in `smart_zoom` in `crates/jolt-workbench/src/editor_area/image_viewer.rs`.
- **Fork** could cap the initial zoom at the largest step that keeps the whole picture visible.
