# Visual parity checks

Use a dedicated, source-built Community project frame with the local
[inspection port](architecture.md#testing-the-ui). The runner opens this checkout's
`LICENSE` in that frame and changes focus, selection and hover. It leaves the file open
and resets the inspection target to `use frame`. Use the port's `windows` command to
find the project index. Never use a paid build as a reference.

The editor suite expects the Islands dark theme, a single editor group with the
fixture as its first tab, Project visible on the left, and room for the popup.
Keep the frame, tool window layout and system scrollbar settings consistent across
runs. The tested Community frame was 1362 × 1005 at one image pixel per point.
Jolt starts separately with a temporary home and socket, and resizes to match.
The runner never sends input to the development instance.

## Capture and replay

From the repository root, set `IJ_INSPECT_SOCKET` to the reference socket and
replace frame 0 with the desired index. Use a fresh output directory without spaces
on each invocation. Keep reports local since full frames can contain project data.

```sh
cargo build -p jolt --features debug-port
python3 -m venv target/parity-env
target/parity-env/bin/pip install 'Pillow>=10'
target/parity-env/bin/python -m unittest discover scripts/parity
target/parity-env/bin/python scripts/parity/run.py \
  --ij "$IJ_INSPECT_SOCKET" --frame 0 --output target/parity/baseline

# After rebuilding the debug binary, compare both apps against the saved run.
target/parity-env/bin/python scripts/parity/run.py \
  --ij "$IJ_INSPECT_SOCKET" --frame 0 --output target/parity/replay \
  --baseline target/parity/baseline --budget 40
open target/parity/replay/index.html
```

The baseline is an immutable input to the replay. Review a new run before using
it as a replacement. The default budget is zero. The example allows for a blinking
caret, which changed 36 pixels in one replay. This tolerance applies to every
static crop. Use `--threshold 0 --budget 0` for strict comparisons.

## Read the report

- Each strip shows Community, Jolt and four times the absolute channel difference
  at native resolution. The metrics use the original RGB values. MAE is the mean
  absolute channel error. A pixel counts against the budget if any channel changes
  by more than `--threshold` (default 10).
- The suite finds the first-line selection in each frame to align editor crops.
  `run.json` records both origins and the popup rectangle. Origin changes across
  runs fail the check. Use `frame-*.png` to inspect surrounding layout. These
  coordinates are only for verification and must never supply product constants.
- Community uses GPU `vcapture` throughout. The runner matches the heavyweight
  popup's screen bounds to a native window and captures it separately. Jolt draws
  the menu in its frame. Its comparison covers the reference menu extent, so
  check the full frame for overflow. Action visibility can depend on the popup
  invocation context and installed plugins.
- With a baseline, links show before, after and difference for each app separately.
  `results.json` lists failures. Static drift over budget in either app or a moved
  origin returns a nonzero status. Cross-app differences remain visible even when
  both apps match their respective baselines. Incompatible fixtures, sizes or
  suites abort the comparison.
- Scrollbar hover and exit are sampled concurrently on independent clocks.
  Each interval runs from sending the capture request until its reply, relative
  to dispatching that phase's pointer event. The table compares each sample to
  the same app at rest. Timed samples are excluded from the static failure budget.
  Jolt's `capture PATH X Y WIDTH HEIGHT` crops before PNG encoding. Both ports
  redraw on demand and can perturb animation scheduling. The report cannot
  establish display refresh rates, dropped frames or exact presentation times.

## Trace animation work between screenshots

On macOS, add `--ij-pid PID` with the process ID of the source-built Community
instance. Use the bundled JBR 25 with `jcmd` and `jfr`. The runner checks that
the PID owns the inspection socket. Keep other clients off both ports and other
Community windows idle. Java Flight Recorder observes the whole JVM.

```sh
target/parity-env/bin/python scripts/parity/run.py \
  --ij "$IJ_INSPECT_SOCKET" --ij-pid "$IJ_PID" --frame 0 \
  --baseline target/parity/baseline --budget 40 --output target/parity/trace
```

The trace repeats the pointer sequence separately from the pixel samples. No
screenshot requests run during this pass. The report aligns each app's events
to the entry and exit commands on its own clock. Hover a bar for the interval
or inspect `frames.json` for timings in microseconds. The raw recording stays in
`community.jfr`. A named, time-limited recording collects only method traces.

- Community counts the outer Swing repaint pass once and records calls to
  `ButtonlessScrollBarUI.paintThumb` and its three animators' `paintNow` methods.
  These anonymous classes are specific to the reference build. Check their
  numbers in `intellij.platform.ide.impl.jar` when updating upstream. An animator
  can advance even if the window is occluded and Swing skips the actual paint.
- Jolt's `trace-start` begins collecting gpui journal entries for the selected
  window. `trace-stop` returns JSON with draw durations, submissions, skipped
  callbacks, pointer dispatch markers and any lost entries. Editor scrollbar
  timer steps are app-wide and include the entity ID, animator and frame number.
  The port draws around synthetic input even when the display link is idle.
- If gpui reports no submissions, the runner repeats the action with
  `trace-start offscreen`. This mode services pending draws and frame callbacks
  for up to ten seconds. The report labels those extra draws separately.
  Submission is a handoff to the platform. Neither a submission nor a Swing
  repaint confirms what reached the display. The trace records events and
  durations, while pixel captures remain sampled.

## Check live resize layout

Add `--resize` to the paired run to exercise the disposable Jolt window with
the Git Log visible. The runner traces ten resize requests, then grows and
shrinks the window. For each direction it compares a band of the nested log
panels drawn with `capture-once` to the usual two-pass `capture`. This catches
dividers and toolbars that need an extra layout pass. The report includes
the first and settled images, difference strips and median draw time.

The timings are for gpui draws in the debug build, including any work driven
by the offscreen trace. AppKit applies a resize asynchronously, and several
draws can occur per request. These counts do not measure monitor refresh or
prove that every native resize event was presented.

The resize check also compares the avatar and project label, Project header
and tree, editor tabs, toolbar actions, breadcrumbs and status widgets against
their positions relative to the corresponding window edge. It includes a
one-point step to reveal alternating rounding errors. The Project tool window
is activated so its header actions remain visible. On macOS, the debug port's
`layer` command reports the backing layer's size, scale, gravity and live resize
state. The check verifies top-left placement at each size. Ordinary screenshots
alone cannot detect stretching of the previous drawable by the compositor.

## Drag tabs between displays

Use a disposable project window with a text file open. Choose a source pane
larger than the destination work area, then repeat with a narrow split. Include
a destination with a different scale and a negative desktop origin when available.

1. Start a tab drag with `down` and `move`. While over the editor, use
   `windows`, `use N` and `capture` to inspect the separate tab label.
2. Return to the source with `use 0`. Move over the Project tool window and
   then beyond the main window onto the other display. Capture the preview at
   each step. Expect the dragged document's visible lines and scroll position,
   with the longer edge scaled to about 220 logical points. Check `layer` on
   macOS to distinguish a scale change from a change in logical size.
3. Move back over the editor. Verify the label returns and Escape closes
   the preview. Repeat with a single move from the tab to the other display.
4. Release there with `up`. Check the actual native window frame against
   the destination's usable bounds, including the title bar. A small split
   should retain its pane size. A large one should fit entirely on screen.
   On macOS GPUI reports display-local bounds, so also check global position
   in the window server's window list.

On Wayland inspect the inline image in the source window. The compositor
controls placement of the detached window.

### Check the label and cursor over text

On macOS, use a disposable Community frame with a text file open. While
dragging its tab over editor text, use a second terminal to select the
`DragImageDialog` listed by `windows` with `use N`. Save the entire label
with `vcapture PATH` and restore `use frame`. The Community port can capture
the drag but its `hover` command cannot start one.

Open the same file in a disposable Jolt instance at the same scale, with
matching theme, font and tab settings. Supply a point inside the file name
and a point over editor text in Jolt window coordinates. For example,

```sh
target/parity-env/bin/python scripts/parity/tab_drag.py \
  --jolt "$JOLT_DEBUG_SOCKET" --reference /tmp/drag-ij.png \
  --output target/parity/drag --tab 575 62 --text 532 96
```

The check requires one source window and a separate preview window. It checks
I-beam → arrow → I-beam across drag and Escape, compares every label pixel
without rescaling and writes a comparison strip. The default per-channel
threshold is 10. Use `--threshold 0` for strict equality. Expect a dimmed
icon and name without a selected outline, close button or file status badge.
Also capture both native windows with `screencapture -x -o -l WINDOW_ID PATH`
and compare RGBA including the corners. The ports capture the content before
macOS applies the window mask and opacity.

### Check the detached editor frame

Use a disposable project with two different text files and no pending edits.
Drag one tab onto the other screen in both builds. In Community use `windows`
to locate the file's `MyJFrame`, then `use N`, `tree PATH`, `vcapture PATH`
and `use frame`. In Jolt select the new window after the transient drag image
closes. Check `layer`, `bounds`, `active` and `capture PATH`. On macOS the
Community capture includes the native title region. Align using the root pane
insets from the component tree. Compare active with active, using `fakeactive`
only on the disposable Jolt instance if necessary.

- Check the empty toolbar borders, tab label, hover over the close button,
  entry point at the opposite end and child status bar without breadcrumbs.
  Compare at the same backing scale. Plugin-specific widgets may differ.
- Edit the detached file, pin and unpin the modified tab, then save. Check
  that the original frame still shows the other file. Open the tab, gutter,
  editor, line separator and encoding menus in turn. Force a capture of the
  main frame while each is open and verify the popup stays in the child.
- Click the child caret position and jump to a different line. Toggle the
  lock twice on a writable disposable file. Verify only the child file's
  permissions changed. On Unix use a file writable only by its owner.
- Drag the child tab back over the main editor and release. Verify the child
  closes, the tab returns and the viewport and undo history survive.
  Detach again and close the tab. The child should close without reopening
  the tab in the main editor. Reopen Closed Tab should restore the file.
