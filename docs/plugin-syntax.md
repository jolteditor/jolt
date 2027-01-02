# Shared syntax for client plugins

**Proposal.** Let a client plugin ask about the document Jolt already parsed. Keep editing
decisions in the plugin and keep the document, syntax trees and undo history in the host.
The first experiment is Markdown link paste. The API and scheduling model are still open.

## Which layer answers which question?

- A [TextMate grammar](https://code.visualstudio.com/api/language-extensions/syntax-highlight-guide)
  uses regular expressions to assign scopes to tokens for highlighting. Jolt uses Tree-sitter
  for Markdown.
- [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) builds a concrete syntax tree and
  can reuse unchanged parts after edits. A grammar defines the structure. A query matches
  patterns in that structure and names the matches, called captures.
- IntelliJ's [PSI](https://plugins.jetbrains.com/docs/intellij/psi.html) provides a language-aware
  model with APIs for syntax and semantics, including [resolving a usage to its declaration](https://plugins.jetbrains.com/docs/intellij/psi-references.html).
  Jolt uses language servers for cross-file navigation, diagnostics and refactoring.

## Markdown today

[The plugin manifest](../plugins/markdown/plugin.toml) associates the WASM component with
the language ID and contributes actions and a toolbar. Language registration is still native.

| Resource | Current owner | Proposed owner |
|---|---|---|
| File extensions and language aliases | [File types](../crates/jolt-text/src/file_types.rs) and [language registry](../crates/jolt-syntax/src/language.rs) | Plugin metadata |
| Block and inline parsers | Native `tree-sitter-md` dependency | Host compiles them, plugin selects grammar IDs |
| Highlighting patterns | [Block queries](../crates/jolt-syntax/queries/markdown.scm) and [inline queries](../crates/jolt-syntax/queries/markdown_inline.scm) | Plugin resources |
| Embedded language rules | Registry selects injection queries supplied by `tree-sitter-md` | Plugin declares the rules, host runs them |

The [native syntax service](../crates/jolt-syntax/src/lib.rs) edits the previous tree and
reuses it when parsing the next revision. The WASM formatting code separately caches a rope
and rebuilds its [Markdown tree](../crates/jolt-markdown/src/tree.rs) on demand after changes.
Sharing syntax could avoid duplicate work where both parsers agree.

## Proposed contract

1. **Document access.** Give each call a read-only snapshot identified by document and revision.
   Support bounded UTF-8 byte ranges, lines and position conversion. Keep document identity
   stable across split views. Release borrowed handles when the call ends.
2. **Syntax context.** Return a batch of enclosing nodes for a caret or selection, with language,
   kind and byte range. Include embedded languages and specify which side of a boundary to inspect.
   If current syntax is unavailable, report that explicitly. Never present an edited old tree as current.
3. **Named queries.** Let plugins bundle patterns that the host validates against registered
   grammars and compiles once. Bound query work and result sizes. Return captures in batches.
   Prefer plugin-defined names over hard-coding Markdown concepts in the host API.

Keep GPUI types and Tree-sitter pointers private. Recheck the document revision and selections
before applying a proposed edit. Leave room for plugin-specific parsing when grammar coverage
differs, especially for automatic links and incomplete input.

## First experiment

Reproduce [the existing paste check](../crates/jolt-syntax/src/backdrops.rs) with a named
query over both selection endpoints. Compare decisions against the native implementation for
links, images, code spans, fences, HTML, Unicode boundaries and incomplete markup. Measure
cold and warm latency, bytes transferred and time waiting for current syntax. Check that
switching files and editing a split view cannot reuse stale results.

This experiment tests the API. It does not establish that Tree-sitter can replace the
formatting parser. Compare formatting results and costs separately before removing it.
