# Markdown as a required client plugin

This is the design for the first client-side WebAssembly plugin. The existing Markdown editor is native today.
The branch moves that behaviour into a bundled component. Both forms of preview follow separately.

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

Extend the bundle builder in `crates/jolt-plugins/build.rs`. Today it assumes every plugin directory
produces a language-server component. Discover parts before compiling and register each with its own
WIT world and linker. Keep the existing nine worker plugins working during the transition.

Proposed `plugins/markdown/plugin.toml` fragment

```toml
id = "markdown"
name = "Markdown"
api = "0.1"

[parts]
ui = "markdown.wasm"
```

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
- Coalesce background analysis by revision. Never queue typing behind a long parse. If background work
  needs a separate instance, give it immutable input and disposable caches. Check document identity,
  revision and instance generation before accepting results. Never share mutable guest pointers.
- On a trap, exhausted budget or failed cleanup, discard the result, revoke handles, cancel pending work
  and drop the store. Recreate from host state on next use. After repeated failures surface a diagnostic
  and keep basic editing available. Never replay an edit that Jolt already committed.

Persistent state is a cache. Preferences, undo history, file contents, layout and other durable state
remain with Jolt. Plugin state must be reconstructible from a fresh snapshot and current settings.
