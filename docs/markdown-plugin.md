# Markdown as a required client plugin

Markdown is the first required client-side WebAssembly plugin. Both forms of preview follow separately.

## Current implementation

The first Markdown editor in a project activates the component. The host checks the ID returned by
`initialize` against the manifest. Editors in the project share that session, including split views.
Bold, Italic, Strikethrough, Code and Create Link query `states` together and use `toggle` for both shortcuts
and toolbar clicks. The guest chooses inline delimiters or block fences and handles indentation
inside quotes and lists. The static toolbar group, icon references and key bindings live in
`plugins/markdown/actions.xml`. Jolt embeds it at build time and uses the native action registry
to resolve user keymaps, order and labels even before the component starts. Dynamic registration
and migration of the remaining resources are still pending.

For Create Link, Jolt asks the component whether each selection needs a destination. Only a
positive request during link creation triggers a clipboard read, at most once per command.
Jolt passes a recognized address or resolved file path. The component can place the caret and
select text inside a replacement using UTF-8 byte offsets. Jolt checks both against the inserted
string before applying the edit. Removing links and wrapping selected URLs skip clipboard access.

The component also handles heading levels, normal text, bullets, numbered lists and task lists.
The host passes each active caret separately from the selection bounds and supplies the editor's tab
width when applying an edit. Each group of menu choices shares one state calculation. The component
builds a line index lazily for these actions. A list proposal can ask the host to include a newly
inserted marker in a selection that began at the line start.

Typing, paste, highlighting, toolbar visibility and rendering stay native. The block parser in
`jolt-markdown` is shared with smart keys until their migration. The old inline and link handlers in
the editor are compiled only for differential tests.

The host retains the last acknowledged rope per instance. On the first query it sends a full
`snapshot` within the existing 2,500 KiB formatting limit. Caret moves and equal text need no
source transfer. For changed text the host compares rope chunks from both ends, then sends one
`update` covering the difference on UTF-8 boundaries. Distant edits can include unchanged text
between them. When the replacement contains the entire nonempty document, Jolt sends a snapshot.

The guest checks the base revision, next revision and byte range before changing its rope. A
rejected update triggers a full snapshot in the same call. A restarted instance also starts with
a snapshot. List queries read the rope directly. Queries that need the parse tree rebuild it on
first use after a change. Comparing ropes and rebuilding the tree can still take linear time.
Measure input latency before moving typing into the component.

For now a proposal covers one selection. The host validates the revision and right-to-left UTF-8
replacements, including a possible caret advance into inserted delimiters. Jolt tracks selection
direction and affinity while applying each proposal to a private draft, last caret first except when
creating links in caret order. Only the
final difference and carets reach the editor as a single named undo command. An error discards the
draft. No clipboard, worker, GPUI or filesystem access enters the component.

`jolt_plugins::client::Runtime` shares compiled code and accounting across sessions. The workbench
uses provisional limits of 64 MiB per instance, 512 MiB total and 500 million fuel units per
invocation. The host can override them through `Limits`. Revisit these safeguards after benchmarking editing. Three failed calls suspend the component for that project session.
The current diagnostic goes to the log. The `clientplugins` debug command shows logical memory
usage across the client and per-plugin counts for the front project. The current instance tracks
full snapshots, attempted updates and source bytes sent, excluding WIT metadata and results.

### Checking the runtime

Run `cargo test --locked -p jolt-plugins` to check the worker catalogue, the absence of client imports,
memory ceilings, proposal validation, repeated string returns and recovery after a trap.
Run `cargo test --locked -p jolt-editor --lib markdown` for native and guest comparisons, including
selection direction, Unicode, tables, multiple carets, viewers and toolbar undo. In a debug build, use
`clientplugins` before and after opening two Markdown files in the same project. Expect one start.
Open another project with Markdown to check that it gets its own instance. Closing that project
should release its charge while leaving the first project running. Dropping the worker connection
should leave both the start count and current memory unchanged.

In the initial macOS debug build each Markdown instance accounted for 1,179,648 bytes of Wasm
linear memory. Two projects used 2,359,296 bytes in total. Closing the second returned the current
charge to 1,179,648. These figures describe the minimal component before moving editing code.
They do not measure resident memory and are not test thresholds.

## Decisions for the first release

- Ship Markdown with every client. It cannot be disabled or uninstalled independently. Check its manifest,
  interface version and assets when building and packaging Jolt. The platform can depend on its presence.
- Run the UI part in the client, including for remote projects. Typing, formatting and undo must work offline
  on unsaved text. Markdown needs no worker part initially.
- Keep a warm instance across calls. Jolt owns the document and can recreate the instance at any time.
- Keep GPUI behind the host boundary. Version the WIT contract independently of the GPUI dependency.
- Preserve the existing editor. Leave split preview and inline live preview for a follow-up branch.
  If we expose a layout button before then, disable it with Jolt's dashed purple unimplemented mark
  and a tooltip explaining that preview is unavailable. Keep source usable and avoid a dead click.

Required packaging lets us rely on a Markdown provider without maintaining a second native implementation.
A runtime fault must still leave text accessible. A missing component is a build or installation error.
A failed invocation is recoverable and must never take the user's unsaved document with it.

## Packaging and compatibility

The build script in `jolt-plugin-catalog` reads manifests in plugin ID order and embeds their static
resources. The action registry can load these without starting a component or linking Wasmtime.
The bundle builder in `crates/jolt-plugins/build.rs` uses the same catalogue to check each component
against its declared WIT world and emit separate worker and client bundles. The client activation list
uses the syntax language ID. The current `plugins/markdown/plugin.toml` is

```toml
id = "markdown"
name = "Markdown"
api = "0.1"
languages = ["markdown"]

[parts]
ui = "jolt_plugin_markdown.wasm"

[contributes]
actions = "actions.xml"
selection-toolbar = "Markdown.Toolbar.Floating"
```

A bundled UI plugin can declare a local XML action descriptor and optionally name a group in it
as the selection toolbar for its languages. The build rejects competing toolbars for a language.
Languages without a contribution keep the existing code toolbar rules. Ordinary buttons use the
descriptor order, separators, labels and icons. Jolt queries the owning component for their states
by action ID and runs button presses through its edit interface. The heading and list pickers,
Markdown visibility rules, shortcut contexts and link destination permission still use native
adapters. This registration is static and does not support installing plugins at runtime.

Jolt's bundled plugin catalogue determines which IDs are required. A third-party manifest cannot make
itself mandatory. Register actions, settings, file types, messages, icons, schemes and queries from
package resources before any editor opens. Keep existing action IDs, keymap contexts, theme keys and
stored settings names. Instantiate code lazily on first use. Load client code from the local bundle
even when the project belongs to a remote worker.

Use generated component bindings and a small Rust SDK for ergonomics. Define interfaces around
editor operations, actions and native UI contributions. Add rich documents when preview needs them.
Keep the first version private to the bundle while we learn. Test a previously compiled fixture against
host changes. A GPUI upgrade should change only native adapters. A breaking WIT change requires
a new interface version or an explicit compatibility adapter.

## Lifetime and scheduling

Start with one persistent Wasmtime store and instance per client plugin per open project session.
Share compiled code across stores. Editors, splits and windows for the same project share analysis by
document ID and revision. Keep caret, selection and toolbar state separate by editor ID. A standalone
editor gets a client-local session. Closing the final view releases view state. Closing the document
evicts its analysis. Closing the session drops the store. Reconnecting the worker leaves UI state intact.

Keep the existing worker contract of a fresh instance per invocation. Those calls have different trust
and project access rules. Introducing persistent worker instances is a separate decision.

- Serialize entry into each instance. Do not call the guest recursively from a host import. Queue events
  caused by an edit until the transaction completes. Keep guest calls out of layout and paint.
- A key handler may synchronously read a bounded snapshot and propose an edit. It cannot block on files,
  a worker or arbitrary UI operations. Reset fuel on every call, limit host work separately and measure
  time spent in imports. The existing worker fuel allowance is unsuitable as a typing latency target.
- Cache action availability by document revision, editor selection and settings generation. Invalidate
  it on changes. Do not invoke WASM once per menu item per frame.
- Coalesce background analysis by revision. Break long operations into bounded steps so typing can
  take priority between calls. Check document identity, revision and instance generation before
  accepting results.
- On a trap, exhausted budget or failed cleanup, discard the result, revoke handles, cancel pending work
  and drop the store. Recreate from host state on next use. After repeated failures surface a diagnostic
  and keep basic editing available. Never replay an edit that Jolt already committed.

Persistent state is a cache. Preferences, undo history, file contents, layout and other durable state
remain with Jolt. Plugin state must be reconstructible from a fresh snapshot and current settings.

## Allocation, return values and cleanup

Plugins hand back **values**. Each side frees its own allocations. A result that must outlive a call
is an owned host value or an explicitly managed resource. No raw address crosses the public interface.

| Data | Ownership and lifetime |
|---|---|
| Source text and undo history | The client holds the authoritative snapshot. A call borrows access to a particular revision. |
| Input strings, records and lists | Generated bindings lower arguments into guest memory as needed. Guest code follows the generated Rust ownership rules. |
| Returned edits, strings and UI descriptions | Wasmtime lifts them into owned host values. The guest's generated post-return code releases temporary guest result storage. Jolt drops its copy when finished. |
| Guest parse trees, indexes and scratch buffers | The plugin owns them across calls. Evict on document close, replacement or cache pressure. Bound total retained bytes per instance. |
| Host resources | Use borrowed WIT resources for call-scoped access. If an owned resource becomes necessary, give it an explicit drop path backed by the store's resource table and revoke it on teardown. |
| Native views, images, subscriptions and pending work | Jolt owns these. Closing a view or invalidating a contribution releases its resources independently of guest cooperation. |

For example, Toggle Bold borrows a snapshot and returns edits plus the proposed selections. Jolt receives
owned strings and ranges, validates the result and applies it in one undoable command. No guest allocation
needs to live until Undo. The plugin cannot retain a borrowed snapshot after the call. A cache may retain
derived data keyed by an opaque document ID and revision, subject to its budget.

### What the bindings already do

Jolt pins Wasmtime 52.0.0 in `Cargo.lock` and the plugin workspace pins wit-bindgen 0.64.1.
For a typed component call, Wasmtime invokes the canonical ABI post-return hook automatically when
present. Its old explicit `post_return` method is a deprecated no-op. The guest bindings generate cleanup
for results that need it. See Wasmtime's `src/runtime/component/func/typed.rs` and wit-bindgen-rust's
`src/interface.rs` and `src/bindgen.rs` at those versions. Recheck this when changing bindings.

Do not add a second plugin `free` export or have Jolt free guest pointers. A normal WIT error result
uses the same ownership rules as success. A trap can interrupt cleanup, so discard the store on failure.

### Keeping memory bounded

Freeing a guest allocation makes space reusable by the guest allocator. Linear memory can stay at its
high-water mark. Dropping the store releases the instance's memory to the runtime. Process RSS alone
cannot distinguish a reusable allocation from a leak.

- Bound linear memory and tables per store, plus host resource counts, snapshot lifetimes, queued work
  and total cache bytes. The current 64 MiB worker limit is a starting point for measurement.
- Limit text reads, edits, result sizes and nesting. Use bounded batches where a large result could
  allocate too much on the host before validation. Charge host allocations independently of guest fuel.
- Measure cold and warm calls, guest pages, live allocations in a test guest, host handles and retained
  host bytes. Repeat equal-sized calls until usage stabilises. Check repeated open and close, large then
  small documents, returned lists of strings, cancellation, traps and store recreation.
- Notify plugins of normal close for cleanup, but never depend on a guest destructor after a fault.

### Growth policy for persistent instances

Use Wasmtime's standard allocator. Large operations run in the same persistent instance as ordinary
editing. Accept its high-water mark within budget for the session. A configurable ceiling lets the
instance grow on demand without allocating the maximum up front. Choose defaults after measuring
representative projects, including several open at once.

Jolt decides the effective limit for each plugin and enforces a shared client budget across stores.
Use [ResourceLimiter](https://docs.wasmtime.dev/api/wasmtime/trait.ResourceLimiter.html) to account
for initial linear memory and subsequent growth. Reserve the increase against both budgets before
allowing growth, undo the reservation if growth fails, and release the store's charge on teardown.
Track logical bytes separately from virtual address reservations and resident memory. Lowering a
limit only constrains future growth.

Keep documents, syntax trees, undo history, decoded images and rendered views in the host.
For a 1 GiB input, offer bounded range reads through a snapshot handle and process results in batches.
If an operation genuinely needs more scratch space than allowed, report the resource limit and leave
the document unchanged. Test both a handled allocation failure and a guest allocator that traps.

Measure growth requests, denials, peak linear memory and retained host resources by plugin.
Check that repeated workloads reuse capacity and that concurrent projects respect the shared budget.
If retained physical memory proves costly, revisit reclamation inside the runtime without changing
the plugin contract. A custom Wasmtime memory creator cannot observe individual guest frees.
The [WebAssembly memory control proposal](https://github.com/WebAssembly/memory-control/blob/main/proposals/memory-control/Overview.md)
describes discarding unused pages while preserving the address range. The first release has no
dependency on that proposal.

## Moving today's editor support

See [Shared syntax for client plugins](plugin-syntax.md) for current grammar ownership,
the proposed snapshot and query APIs, and the Markdown paste experiment.

| Area and current source | Plugin contribution | Platform responsibility |
|---|---|---|
| `jolt-text/src/file_types.rs`, `jolt-workbench/src/file_type.rs` | Extensions, display name and icon | File type lookup, opening and associations |
| `jolt-syntax/src/language.rs`, Markdown and inline queries | Grammar IDs, queries, fence languages and language-specific rules | Native incremental tree-sitter execution and highlighting of injected languages |
| Syntax scopes, folding, crumbs, paths and editor backdrops | Heading structure, ranges, link targets, quote and fence styles | Folding UI, hit testing, navigation, file lookup and painting |
| `jolt-markdown/src/blocks.rs`, `smart_keys/markdown*.rs`, `editor/smart_typing.rs` | Lists, quotes, numbering, indentation, pairing, table navigation and paste rules | Input routing, composing text, multi-caret editing, transaction and undo |
| `markdown_styling/`, `editor/markdown_toolbar.rs`, `plugins/markdown/actions.xml` | Formatting commands, active states, heading and list choices, visibility and shortcuts | Keymap resolution, toolbar positioning, native menus, focus and tooltips |
| `editor/on_save.rs`, paste, joining, templates and path suggestions | Preserve hard breaks, determine context and propose edits or completions | Save policy, access checks, clipboard handling and asynchronous project services |
| `jolt-settings`, `jolt-theme`, `jolt-ui/src/advanced_settings.rs` | Settings descriptors, defaults, messages, samples and colour keys | Native controls, storage, migration and theme lookup |

Register the existing compiled grammars by ID first. Loading arbitrary grammar binaries is out of scope.
Keep platform Markdown consumers such as LSP documentation and release notes working outside a project.
They can use the required plugin for parsing through a client-local session if we consolidate readers later.
Avoid making presentation of basic application UI depend on a healthy project instance.

### The contract to prove first

Start with Bold and Italic. Keep the WIT vocabulary small enough to exercise with real actions.

1. The host resolves the keymap context and supplies an opaque document ID, revision, selection set,
   settings and a borrowed snapshot. Use half-open UTF-8 byte ranges in the contract, checked for valid
   boundaries. Convert at the adapter to the editor's character offsets. Preserve selection direction.
2. The plugin returns enabled and checked states for a batch of actions. A disabled shortcut falls through
   to its next binding. For example, Command-B in link text can still go to the declaration.
3. A handler returns pass, handled without edits, or one proposed transaction. Bundle relevant lines with
   hot calls and offer bounded range reads for additional context. Avoid copying the whole file per key.
4. Edits refer to the input revision. Returned selections refer to the resulting text. Reject stale,
   overlapping, out-of-bounds or invalid results before mutation. Check write access and execute through
   the editor's existing named command mechanism. On failure before commit, allow ordinary handling once.
   After commit never retry input, even if a subsequent notification fails.
5. Publish the new revision and invalidate affected caches. A revision gap requires resynchronisation.

Keep host presentation native. A toolbar contribution describes ordered buttons, toggles, menus, groups
and separators by ID. Jolt provides placement, live state, keyboard navigation and actual components.
Settings use fields, choices and enablement rules. Add more general declarative UI only as features need
it. No GPUI types, Rust trait objects, callbacks into a live editor, window coordinates or drawing trees
belong in the editor contract.

## Branch milestones and checks

1. **Client runtime.** Load a required UI-only fixture through the bundle builder. Verify separate
   linkers, no WASI, no worker imports, isolated projects, persistence across calls and recovery after
   a trap. Exercise resource cleanup and compatibility with the existing worker plugins.
2. **Formatting.** Move Bold and Italic through the real WASM boundary. Compare text, selections,
   shortcuts and undo against the native implementation. Include Unicode, multiple carets, split views,
   read-only files, stale revisions and disconnected projects.
3. **Contributions.** Move the rest of the styling actions, floating toolbar, menus, settings and
   resources. For Create Link the host supplies an eligible address or resolved relative path only
   when the action requests it. The guest never gets unrestricted clipboard or file access.
4. **Typing.** Migrate the block reader, smart keys, tables, paste, joining and save rules. Run the
   existing cases through both implementations. Compare release-build latency and bytes copied on
   ordinary documents and the 150,000-line list described in [Features](features.md#markdowns-lists-quotes-and-tables).
   Record cold and warm latency separately, including tail latency and renumbering work.
5. **Language integration.** Route remaining file, syntax, folding, heading, decoration and path rules
   through registered providers. Verify settings and shortcuts survive upgrade. Retire duplicate native
   paths after differential tests and reference UI checks pass. Audit remaining Markdown references and
   document platform consumers that intentionally remain.

Commit and push each verified milestone to `feature/markdown-plugin`. Keep both previews out of the
first implementation. Their designs below explain which extension points to leave room for.

## Follow-up branch for previews

### Source and rendered document side by side

Extract the SVG layout controls in `jolt-workbench/src/editor_area/image_viewer.rs`, the tab strip and
group layout into a shared text editor with preview. Preserve SVG behaviour as the first native provider.
Markdown supplies the first WASM provider. Support source only, side by side, stacked and preview only,
including splitter position, focus, layout preferences and navigation in both directions.

Prefer a native rich document renderer. The plugin parses Markdown and returns a structured document
with stable node IDs and source ranges. Start with headings, paragraphs, styled runs, lists, task items,
quotes, code fences, links, images and tables. The host owns typography, wrapping, selection, copying,
scrolling, accessibility, theme resolution, image decoding and syntax highlighting for code fences.
Inspect `jolt-ui/src/documentation_pane.rs` for reusable layout and text primitives. Keep parsing rules
independent from the renderer so other formats and documentation views can reuse it.

- On a revision change, coalesce work and parse off the input path. Discard stale results and preserve
  the visible source anchor across reflow, including when images finish loading. Start with bounded
  full results and add incremental block replacement and virtualisation when measurements justify them.
- Map visible blocks to source ranges to synchronise scrolling and reveal source on navigation.
  Track which pane initiated a scroll to avoid feedback loops. Preserve independent state in splits.
- Resolve relative image and link references through the host against the document's project, including
  remote paths. Use cached resources or placeholders while disconnected. Route external navigation
  through user actions and host policy. No implicit arbitrary network access or script execution.
- Treat inline HTML as a supported safe subset or escaped text. Record fidelity gaps against the
  Community JCEF preview. Revisit browser rendering, custom CSS, diagrams, maths and export separately.

### Live preview inside the editable text

The second mode decorates the source editor itself. The plugin proposes revision-scoped text styles,
concealed syntax ranges, line markers, quote bars, inline or block content and actions such as toggling
a checkbox. Reveal delimiters around active carets and selections. Never rewrite text merely to display it.

The host must preserve source-to-screen mapping, selection, IME composition, wrapping, variable line
heights, accessibility, hit testing, copy and undo. Begin with emphasis and headings, then test code
fences, lists, tables and images. Reuse the same source mapping and resource policy as split preview.
Keep high-frequency caret presentation local to the host wherever declarative rules suffice.
