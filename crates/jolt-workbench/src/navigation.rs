// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/actions/GotoDeclarationOrUsageHandler2.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/actions/GotoDeclarationOnlyHandler2.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/actions/GotoTypeDeclarationHandler2.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/GotoImplementationHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/GotoTargetHandler.java
// - platform/lang-impl/src/com/intellij/ide/actions/GotoRelatedSymbolAction.kt
// - platform/lsp-impl/src/impl/features/navigation/LspDefinitionSymbol.kt
// - platform/lsp-impl/src/impl/features/navigation/LspGotoImplementation.kt

//! Going from a name to its declaration, its type's, or its implementations, as the language
//! servers know them.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Task, WeakEntity, Window};
use jolt_editor::{Editor, NavigationProvider};
use jolt_lsp::types::SymbolKind;
use jolt_lsp::{Client, Destination, FileSymbol, Links, Reference, Target};
use ropey::Rope;

use crate::editor_area::{EditorArea, EditorAreaEvent};
use crate::find_files::ALL_PLACES;
use crate::language_servers::LanguageServers;
use crate::target_popup::{self, TargetPresentation, TargetRows};
use crate::usage_view::{LanguageUsages, UsageSearch, popup};

/// The navigation of a file's editors.
pub(crate) struct Navigator {
    pub servers: WeakEntity<LanguageServers>,
    pub editors: WeakEntity<EditorArea>,
    pub path: PathBuf,
    pub root: PathBuf,
}

fn destination(action: &str) -> Destination {
    match action {
        "GotoTypeDeclaration" => Destination::TypeDefinition,
        "GotoImplementation" => Destination::Implementation,
        _ => Destination::Definition,
    }
}

impl Navigator {
    /// What the servers know of `offset`, and the text they know it of.
    fn ask(&self, action: &str, offset: usize, cx: &App) -> Option<(Rope, impl Future<Output = Vec<Links>> + Send + use<>)> {
        let servers = self.servers.upgrade()?;
        let mut text = None;
        let mut asked = Vec::new();
        for client in servers.read(cx).clients_of(&self.path) {
            if let Some(links) = client.links(destination(action), &self.path, offset) {
                text = text.or_else(|| client.text(&self.path));
                asked.push(links);
            }
        }
        Some((text?, futures::future::join_all(asked)))
    }

    fn reference(&self, action: &'static str, offset: usize, cx: &App) -> Option<Task<Option<Reference>>> {
        let (text, asked) = self.ask(action, offset, cx)?;
        let path = self.path.clone();
        // `fallbackToShowUsagesOnSelfDefinition`.
        let declarations = action == "GotoDeclaration";
        Some(cx.background_spawn(async move { jolt_lsp::resolve(asked.await, &path, &text, offset, declarations) }))
    }
}

impl Navigator {
    /// `GotoRelatedSymbolAction`. The only thing related so far is a header's source file, and the other way round, so there is
    /// nothing to choose from.
    fn go_to_related(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let asked: Vec<_> = self.servers.upgrade().map_or_else(Vec::new, |servers| {
            servers.read(cx).clients_of(&self.path).filter_map(|client| client.source_or_header(&self.path)).collect()
        });
        let editors = self.editors.clone();
        window
            .spawn(cx, async move |cx| {
                let found = futures::future::join_all(asked).await.into_iter().flatten().next();
                cx.update(|window, cx| match found {
                    Some(path) => editors.update(cx, |editors, cx| editors.open(path, window, cx)).unwrap_or_default(),
                    None => editor.update(cx, |editor, cx| editor.nowhere_to_go("GotoRelated", window, cx)),
                })
                .ok();
            })
            .detach();
    }
}

/// Where the targets are shown to be: the text of each one's file, from its document or the disk.
pub(crate) async fn texts(targets: &[Target], editors: &WeakEntity<EditorArea>, cx: &mut AsyncApp) -> HashMap<PathBuf, Rope> {
    let mut texts = HashMap::new();
    let mut unread = Vec::new();
    for target in targets {
        if texts.contains_key(&target.path) || unread.contains(&target.path) {
            continue;
        }
        let document = editors.update(cx, |editors, cx| {
            let editor = editors.cached_editor(&target.path)?;
            Some(editor.read(cx).document().rope().clone())
        });
        match document.ok().flatten() {
            Some(text) => drop(texts.insert(target.path.clone(), text)),
            None => unread.push(target.path.clone()),
        }
    }
    let read = cx.background_spawn(async move {
        let read = |path: PathBuf| {
            let document = jolt_editor::document::decode(&std::fs::read(&path).ok()?, &path)?;
            Some((path, document.rope().clone()))
        };
        unread.into_iter().filter_map(read).collect::<Vec<_>>()
    });
    texts.extend(read.await);
    texts
}

/// `navigateOrShowPopup`: goes to the only place, or lets one be chosen at the mouse.
pub(crate) fn show_places(
    editors: WeakEntity<EditorArea>,
    editor: Entity<Editor>,
    title: String,
    targets: Vec<Target>,
    window: &mut Window,
    cx: &mut App,
) {
    if let [] | [_] = &targets[..] {
        let Some(target) = targets.first() else { return };
        return editors.update(cx, |editors, cx| editors.navigate_to_target(target, window, cx)).unwrap_or_default();
    }
    let mouse = window.mouse_position();
    window
        .spawn(cx, async move |cx| {
            let texts = texts(&targets, &editors, cx).await;
            let shown: Vec<_> = targets.iter().map(|target| declaration(target, &texts)).collect();
            let choose = move |editors: &mut EditorArea, index: Option<usize>, window: &mut Window, cx: &mut Context<EditorArea>| {
                if let Some(target) = index.and_then(|index| targets.get(index)) {
                    editors.navigate_to_target(target, window, cx);
                }
            };
            editors
                .update_in(cx, |editors, window, cx| {
                    target_popup::show(editors, &editor, title.into(), TargetRows::Declarations, &shown, Some(mouse), choose, window, cx);
                })
                .ok();
        })
        .detach();
}

/// `computeDefinitionPresentation`.
fn declaration(target: &Target, texts: &HashMap<PathBuf, Rope>) -> TargetPresentation {
    let empty = Rope::new();
    TargetPresentation {
        icon: crate::project_view::file_icon(&target.path.to_string_lossy()),
        text: target.presentable_text(texts.get(&target.path).unwrap_or(&empty)),
        container: None,
        location: Some(target.location_text()),
        location_icon: None,
    }
}

/// `GotoTargetHandler.computePresentation` of an `LspImplementationTargetElement`: its name, its
/// file, and the module it is in.
fn implementation(target: &Target, texts: &HashMap<PathBuf, Rope>, root: &Path) -> TargetPresentation {
    let module = target.path.starts_with(root).then(|| root.file_name().unwrap_or_default().to_string_lossy().into_owned());
    TargetPresentation {
        text: target.name(texts.get(&target.path).unwrap_or(&Rope::new())),
        container: Some(target.path.file_name().unwrap_or_default().to_string_lossy().into_owned()),
        location_icon: module.as_ref().map(|_| "expui/nodes/module.svg"),
        location: module,
        ..declaration(target, texts)
    }
}

/// `createImplementationComparator`: those of the project first, then by what they show, then by place.
fn sort_implementations(targets: &mut Vec<(Target, TargetPresentation)>, root: &Path) {
    targets.sort_by_key(|(target, shown)| {
        let parts = [Some(&shown.text), shown.container.as_ref(), shown.location.as_ref()];
        let text = parts.into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" ");
        let start = target.range.start;
        (!target.path.starts_with(root), text, target.path.clone(), start.line, start.character)
    });
}

/// `JavaMethodNavigationOffsetProvider.shouldStopAt`: the names of methods and classes, and the
/// brace that ends a class.
fn method_stops(symbols: &[FileSymbol], text: &Rope, offsets: &mut Vec<usize>) {
    for symbol in symbols {
        let is_class = matches!(
            symbol.kind,
            // rust-analyzer's kind for an `impl`.
            SymbolKind::CLASS | SymbolKind::INTERFACE | SymbolKind::STRUCT | SymbolKind::ENUM | SymbolKind::OBJECT
        );
        if is_class || matches!(symbol.kind, SymbolKind::METHOD | SymbolKind::FUNCTION | SymbolKind::CONSTRUCTOR) {
            offsets.push(symbol.start);
        }
        if is_class && let Some(last) = symbol.range.end.checked_sub(1).filter(|&last| text.get_char(last) == Some('}')) {
            offsets.push(last);
        }
        method_stops(&symbol.children, text, offsets);
    }
}

/// `MethodUpDownUtil.addStructureViewElements`.
fn all_starts(symbols: &[FileSymbol], offsets: &mut Vec<usize>) {
    for symbol in symbols {
        offsets.push(symbol.start);
        all_starts(&symbol.children, offsets);
    }
}

impl NavigationProvider for Navigator {
    fn link(&self, action: &'static str, offset: usize, cx: &mut App) -> Option<Task<Option<Range<usize>>>> {
        // `LspImplementationDeclarationSearcher` finds nothing without the action performed.
        if matches!(action, "GotoImplementation" | "GotoRelated") {
            return None;
        }
        let finds_usages = self.servers.upgrade()?.read(cx).clients_of(&self.path).any(|client| client.finds_usages());
        let found = self.reference(action, offset, cx)?;
        Some(cx.background_spawn(
            async move { found.await.filter(|found| !found.targets.is_empty() || finds_usages).map(|found| found.range) },
        ))
    }

    fn has_structure(&self, cx: &App) -> bool {
        self.servers.upgrade().is_some_and(|servers| servers.read(cx).clients_of(&self.path).any(Client::finds_file_symbols))
    }

    /// The stops of `JavaMethodNavigationOffsetProvider`, or all that is declared where there are no such.
    fn declarations(&self, cx: &App) -> Option<Task<Vec<usize>>> {
        let servers = self.servers.upgrade()?;
        let client = servers.read(cx).clients_of(&self.path).find(|client| client.finds_file_symbols())?.clone();
        let (symbols, text) = (client.file_symbols(&self.path)?, client.text(&self.path)?);
        Some(cx.background_spawn(async move {
            let symbols = symbols.await.unwrap_or_default();
            let mut offsets = Vec::new();
            method_stops(&symbols, &text, &mut offsets);
            if offsets.is_empty() {
                all_starts(&symbols, &mut offsets);
            }
            offsets.sort_unstable();
            offsets.dedup();
            offsets
        }))
    }

    fn hierarchies(&self, cx: &App) -> (bool, bool) {
        let Some(servers) = self.servers.upgrade() else { return (false, false) };
        let has = |types: bool| servers.read(cx).clients_of(&self.path).any(|client| client.has_hierarchy(types));
        (has(false), has(true))
    }

    fn go(&self, action: &'static str, offset: usize, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        if jolt_editor::USAGES.contains(&action) {
            let usages = LanguageUsages::at_caret(self.servers.clone(), &self.path, &editor, cx).filter(|usages| usages.can_run(cx));
            let source = self.editors.upgrade().map(|editors| editors.read(cx).search_everywhere(cx).0);
            return match usages.zip(source) {
                Some((usages, source)) if action == "ShowUsages" => {
                    // Again, over the hint that says there are none, in the largest scope.
                    let again = editor.read(cx).performed_over_hint();
                    let scope = if again { ALL_PLACES } else { popup::default_scope(&source) };
                    popup::show(usages, source, scope, self.editors.clone(), editor, window, cx)
                }
                Some((usages, source)) => {
                    let usages = usages.in_scope(source.usage_scope(popup::default_scope(&source)));
                    let event = if action == "FindUsages" {
                        EditorAreaEvent::ShowUsages(UsageSearch::Language(usages))
                    } else {
                        EditorAreaEvent::ShowUsagesOptions(usages)
                    };
                    self.editors.update(cx, |_, cx| cx.emit(event)).unwrap_or_default()
                }
                None => editor.update(cx, |editor, cx| editor.nowhere_to_go(action, window, cx)),
            };
        }
        if action == "GotoRelated" {
            return self.go_to_related(editor, window, cx);
        }
        let implementations = action == "GotoImplementation";
        let found: Option<Task<Option<Reference>>> = if implementations {
            self.ask(action, offset, cx).map(|(_, asked)| {
                cx.background_spawn(async move {
                    let mut targets: Vec<Target> = Vec::new();
                    for target in asked.await.into_iter().flat_map(Links::into_targets) {
                        if !targets.contains(&target) {
                            targets.push(target);
                        }
                    }
                    Some(Reference { range: offset..offset, targets })
                })
            })
        } else {
            self.reference(action, offset, cx)
        };
        let Some(found) = found else { return editor.update(cx, |editor, cx| editor.nowhere_to_go(action, window, cx)) };
        let state = |editor: &Entity<Editor>, cx: &App| {
            let editor = editor.read(cx);
            (editor.document().clone(), editor.caret_offset())
        };
        let before = state(&editor, cx);
        let (editors, root) = (self.editors.clone(), self.root.clone());
        let usages = LanguageUsages::at_caret(self.servers.clone(), &self.path, &editor, cx);
        window
            .spawn(cx, async move |cx| {
                let found = found.await;
                // `fallbackToShowUsagesOnSelfDefinition`: the caret is on the declaration itself.
                let declared = action == "GotoDeclaration" && found.as_ref().is_some_and(|found| found.targets.is_empty());
                let targets = found.map(|found| found.targets).unwrap_or_default();
                let texts = if targets.len() > 1 { texts(&targets, &editors, cx).await } else { HashMap::new() };
                let shown = targets.into_iter().map(|target| {
                    let shown = if implementations { implementation(&target, &texts, &root) } else { declaration(&target, &texts) };
                    (target, shown)
                });
                let mut shown: Vec<_> = shown.collect();
                if implementations {
                    sort_implementations(&mut shown, &root);
                }
                cx.update(|window, cx| {
                    let now = state(&editor, cx);
                    // The user has gone on meanwhile, which IntelliJ's modal progress prevents.
                    if !Arc::ptr_eq(&now.0, &before.0) || now.1 != before.1 {
                        return;
                    }
                    if let Some(usages) = usages.clone().filter(|usages| declared && usages.can_run(cx)) {
                        let Some(source) = editors.upgrade().map(|editors| editors.read(cx).search_everywhere(cx).0) else { return };
                        let scope = popup::default_scope(&source);
                        return popup::show(usages, source, scope, editors, editor, window, cx);
                    }
                    editors.update(cx, |editors, cx| choose(editors, action, &editor, shown, usages, window, cx)).ok();
                })
                .ok();
            })
            .detach();
    }
}

fn choose(
    editors: &mut EditorArea,
    action: &'static str,
    editor: &Entity<Editor>,
    targets: Vec<(Target, TargetPresentation)>,
    usages: Option<LanguageUsages>,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let (targets, shown): (Vec<_>, Vec<_>) = targets.into_iter().unzip();
    if let [] | [_] = &targets[..] {
        return match targets.into_iter().next() {
            Some(target) => editors.navigate_to_target(&target, window, cx),
            None => editor.update(cx, |editor, cx| editor.nowhere_to_go(action, window, cx)),
        };
    }
    let (title, rows) = match action {
        "GotoImplementation" => {
            let (rope, offset) = (editor.read(cx).document().rope().clone(), editor.read(cx).caret_offset());
            let name = jolt_lsp::word_at(&rope, offset).unwrap_or_default();
            (format!("Choose Implementation of {name} ({} found)", targets.len()), TargetRows::Implementations)
        }
        "GotoTypeDeclaration" => ("Choose Type".into(), TargetRows::Declarations),
        _ => ("Choose Declaration".into(), TargetRows::Declarations),
    };
    let choose = move |editors: &mut EditorArea, index: Option<usize>, window: &mut Window, cx: &mut Context<EditorArea>| {
        match (index, &usages) {
            (Some(index), _) => {
                if let Some(target) = targets.get(index) {
                    editors.navigate_to_target(target, window, cx);
                }
            }
            // `setCouldPin`: CodeInsightBundle `goto.implementation.findUsages.title`.
            (None, Some(usages)) => {
                let search = usages.clone().showing(targets.clone(), format!("Implementations of {}", usages.name));
                cx.emit(EditorAreaEvent::ShowUsages(UsageSearch::Language(search)));
            }
            (None, None) => {}
        }
    };
    target_popup::show(editors, editor, title.into(), rows, &shown, None, choose, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_lsp::types::{Position, Range};

    fn target(path: &str, line: u32) -> Target {
        Target { path: path.into(), range: Range::new(Position::new(line, 3), Position::new(line, 6)) }
    }

    #[test]
    fn implementations_of_the_project_are_first() {
        let root = Path::new("/work/app");
        let texts = HashMap::from([(PathBuf::from("/work/app/b.rs"), Rope::from_str("fn two() {}\nfn one() {}\nfn one() {}"))]);
        let targets = [target("/lib/a.rs", 0), target("/work/app/b.rs", 2), target("/work/app/b.rs", 0), target("/work/app/b.rs", 1)];
        let mut shown: Vec<_> = targets.map(|target| (target.clone(), implementation(&target, &texts, root))).into();
        sort_implementations(&mut shown, root);
        let shown: Vec<_> = shown.iter().map(|(target, shown)| (shown.text.as_str(), target.range.start.line)).collect();
        assert_eq!(shown, [("one", 1), ("one", 2), ("two", 0), ("a.rs", 0)]);
    }

    #[test]
    fn declarations_show_their_place() {
        let shown = declaration(&target("/work/a.rs", 0), &HashMap::from([(PathBuf::from("/work/a.rs"), Rope::from_str("fn one() {}"))]));
        assert_eq!((shown.text.as_str(), shown.location.as_deref()), ("one", Some("a.rs:1:4")));
    }
}
