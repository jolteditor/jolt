// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/DefaultChooseByNameItemProvider.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ChooseByNamePopup.java (getTransformedPattern)
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GotoClassModel2.java
// - platform/lsp-impl/src/impl/features/workspaceSymbol/LspGoToClassContributor.kt
// - platform/lsp-impl/src/impl/features/workspaceSymbol/LspWorkspaceSymbolContributor.kt
// - platform/lsp/src/api/customization/LspSymbolKindCustomizer.kt
// - platform/lsp/src/api/customization/LspWorkspaceSymbolNavigationItem.kt

//! The classes and symbols Search Everywhere finds, which language servers know.

use std::collections::HashSet;
use std::path::PathBuf;

use jolt_lsp::Symbol;
use jolt_lsp::types::SymbolKind;
use jolt_ui::icons::{file_types, nodes};
use jolt_ui::name_matcher::{MatcherBuilder, MinusculeMatcher};
use ropey::Rope;

/// `DefaultChooseByNameItemProvider.EXACT_MATCH_BONUS`.
const EXACT_MATCH_BONUS: i32 = 5000;
/// `UNIVERSAL_SEPARATOR`.
const SEPARATOR: &str = "\0";
/// `getSeparators`: IntelliJ joins what its language servers find with dots only. Paths in Rust, C++, PHP
/// and Ruby have colons.
const SEPARATORS: [&str; 2] = ["::", "."];

/// A symbol that matches the pattern, how well, and its name's matched ranges.
#[derive(Clone)]
pub(super) struct SymbolItem {
    pub symbol: Symbol,
    /// Found as a class, which comes before the files of its weight; other symbols come after them.
    pub class: bool,
    pub weight: i32,
    pub fragments: Vec<std::ops::Range<usize>>,
}

/// `LspGoToClassContributor.shouldAcceptSymbolKind`.
pub(super) fn is_class(kind: SymbolKind) -> bool {
    matches!(kind, SymbolKind::CLASS | SymbolKind::INTERFACE | SymbolKind::ENUM | SymbolKind::STRUCT | SymbolKind::OBJECT)
}

/// `LspSymbolKindCustomizer.getIcon`.
pub(crate) fn icon(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::MODULE => nodes::MODULE,
        SymbolKind::NAMESPACE | SymbolKind::PACKAGE => nodes::PACKAGE,
        SymbolKind::CLASS | SymbolKind::OBJECT | SymbolKind::STRUCT => nodes::CLASS,
        SymbolKind::METHOD | SymbolKind::CONSTRUCTOR | SymbolKind::EVENT | SymbolKind::OPERATOR => nodes::METHOD,
        SymbolKind::PROPERTY | SymbolKind::KEY => nodes::PROPERTY,
        SymbolKind::FIELD | SymbolKind::ENUM_MEMBER => nodes::FIELD,
        SymbolKind::ENUM => nodes::ENUM,
        SymbolKind::INTERFACE => nodes::INTERFACE,
        SymbolKind::FUNCTION => nodes::FUNCTION,
        SymbolKind::VARIABLE | SymbolKind::ARRAY => nodes::VARIABLE,
        SymbolKind::CONSTANT | SymbolKind::STRING | SymbolKind::NUMBER | SymbolKind::BOOLEAN | SymbolKind::NULL => nodes::CONSTANT,
        SymbolKind::TYPE_PARAMETER => nodes::PARAMETER,
        _ => file_types::ANY_TYPE,
    }
}

/// What to look for: `GotoClassModel2` and `GotoSymbolModel2`'s matching of a pattern.
pub(super) struct Pattern {
    /// The last name in it.
    name: String,
    name_matcher: MinusculeMatcher,
    full_matcher: MinusculeMatcher,
    /// The whole name something must end with to be just what the pattern says (`buildExactMatchPattern`).
    exact: Option<String>,
}

fn with_universal_separator(name: &str, separator: &str) -> String {
    SEPARATORS.iter().fold(name.to_owned(), |name, own| name.replace(own, separator))
}

impl Pattern {
    /// None if there is no name in the text.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        // `patternToDetectMembers` and `removeModelSpecificMarkup`.
        let text = text.strip_prefix('@').unwrap_or(text);
        let text = super::files::transformed(text);
        // `buildNamePattern`: what is after the last separator, but for one at the end.
        let ended = SEPARATORS.iter().find_map(|separator| text.strip_suffix(separator)).unwrap_or(text);
        let start = SEPARATORS.iter().filter_map(|separator| Some(ended.rfind(separator)? + separator.len())).max().unwrap_or(0);
        let name = &text[start..];
        if !name.chars().any(|character| character.is_alphanumeric() || character == '_') {
            return None;
        }
        // `isSearchInAnyPlace`: `ide.goto.middle.matching`.
        let anywhere = if name.trim().chars().count() > 1 { format!("*{name}") } else { name.to_owned() };
        let name_matcher = MatcherBuilder::new(&anywhere);
        let name_matcher = if text.starts_with('*') { name_matcher } else { name_matcher.preferring_start_matches() };
        let exact = with_universal_separator(text, SEPARATOR);
        Some(Self {
            name: name.to_owned(),
            name_matcher: name_matcher.build(),
            full_matcher: MatcherBuilder::new(&format!("*{}", with_universal_separator(text, "*\0*"))).build(),
            exact: (exact.contains(SEPARATOR) && !exact.contains('*')).then_some(exact),
        })
    }

    /// What to ask servers for. They look for the characters of a name in their order, so what only means
    /// something to the matcher is left out, and what is before the name is matched here.
    pub fn query(&self) -> String {
        self.name.chars().filter(|character| character.is_alphanumeric() || *character == '_').collect()
    }

    /// `streamContributor`: how well a symbol matches, by its name with what it is in.
    fn weigh(&self, symbol: &Symbol) -> Option<(i32, Vec<std::ops::Range<usize>>)> {
        let full = match symbol.container.as_deref().filter(|container| !container.is_empty()) {
            Some(container) => format!("{container}.{}", symbol.name),
            None => symbol.name.clone(),
        };
        let full = with_universal_separator(&full, SEPARATOR);
        self.full_matcher.matching_fragments(&full)?;
        let fragments = self.name_matcher.matching_fragments(&symbol.name);
        let degree = match &fragments {
            Some(_) => self.name_matcher.matching_degree(&symbol.name),
            None => self.full_matcher.matching_degree(&full),
        };
        let is_exact = self.exact.as_ref().is_some_and(|exact| {
            // `isExactQualifiedMatch`.
            full.strip_suffix(exact.as_str()).is_some_and(|before| !before.ends_with(|last: char| last.is_alphanumeric() || last == '_'))
        });
        Some((degree + if is_exact { EXACT_MATCH_BONUS } else { 0 }, fragments.unwrap_or_default()))
    }

    /// Those that match, the best first; of one weight, those named exactly so, then as the server has them. What
    /// is found as a class isn't found again as a symbol (`LspWorkspaceSymbolEqualityProvider`).
    pub fn matching(&self, classes: Vec<Symbol>, symbols: Vec<Symbol>) -> Vec<SymbolItem> {
        let mut seen = HashSet::new();
        let place = |symbol: &Symbol| symbol.range.map(|range| (range.start.line, range.start.character));
        let classes = classes.into_iter().filter(|symbol| is_class(symbol.kind)).map(|symbol| (symbol, true));
        let mut found: Vec<_> = classes
            .chain(symbols.into_iter().map(|symbol| (symbol, false)))
            .filter(|(symbol, _)| seen.insert((symbol.path.clone(), place(symbol), symbol.name.clone())))
            .filter_map(|(symbol, class)| {
                let (weight, fragments) = self.weigh(&symbol)?;
                Some(SymbolItem { symbol, class, weight, fragments })
            })
            .collect();
        found.sort_by_key(|item| (std::cmp::Reverse(item.weight), !item.symbol.name.eq_ignore_ascii_case(self.name.trim())));
        found
    }
}

/// Where a symbol's name is in what its server gives for it, which may be all of it (`WorkspaceSymbol.location`).
pub(super) fn name_place(symbol: &Symbol, text: &Rope) -> Option<jolt_lsp::types::Position> {
    let range = jolt_lsp::to_range(text, symbol.range?)?;
    let is_part = |character: char| character.is_alphanumeric() || character == '_';
    // Some have what the symbol is in or its parameters in it.
    let name = symbol.name.split('(').next()?.trim_end_matches(|character| !is_part(character));
    let name = name.rsplit(|character| !is_part(character)).next().filter(|name| !name.is_empty())?;
    let source = text.slice(range.clone()).to_string();
    let at = source.match_indices(name).map(|(at, _)| at).find(|at| {
        let ends = |character: Option<char>| character.is_none_or(|character| !is_part(character));
        ends(source[..*at].chars().next_back()) && ends(source[at + name.len()..].chars().next())
    })?;
    Some(jolt_lsp::to_position(text, range.start + source[..at].chars().count()))
}

/// Leaves out what isn't in a scope's files.
pub(super) fn keep_listed(symbols: &mut Vec<SymbolItem>, files: &[PathBuf]) {
    let mut paths: HashSet<PathBuf> = symbols.iter().map(|item| item.symbol.path.clone()).collect();
    let listed: HashSet<PathBuf> = files.iter().filter_map(|file| paths.take(file)).collect();
    symbols.retain(|item| listed.contains(&item.symbol.path));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str, container: &str, kind: SymbolKind) -> Symbol {
        let container = Some(container.to_owned()).filter(|container| !container.is_empty());
        let path = format!("/p/{name}{container:?}").into();
        Symbol { name: name.into(), kind, container, deprecated: false, path, range: None }
    }

    fn names(pattern: &str) -> Vec<String> {
        let all = vec![
            symbol("area_of", "shapes", SymbolKind::FUNCTION),
            symbol("area", "shapes::Circle", SymbolKind::METHOD),
            symbol("area", "", SymbolKind::FUNCTION),
            symbol("subarea", "", SymbolKind::FUNCTION),
            symbol("Circle", "shapes", SymbolKind::STRUCT),
        ];
        let found = Pattern::new(pattern).map(|pattern| pattern.matching(all.clone(), all)).unwrap_or_default();
        found.iter().map(|item| format!("{} {}", item.symbol.container.as_deref().unwrap_or("-"), item.symbol.name)).collect()
    }

    #[test]
    fn the_best_names_come_first() {
        assert_eq!(names("area"), ["shapes::Circle area", "- area", "shapes area_of", "- subarea"]);
        // What only is in one comes after it.
        assert_eq!(names("circle"), ["shapes Circle", "shapes::Circle area"]);
        assert_eq!(names("area:12").len(), 4);
        assert!(names("::").is_empty() && names("").is_empty());
    }

    #[test]
    fn a_name_is_found_in_its_declaration() {
        use jolt_lsp::types::{Position, Range};
        let text = Rope::from_str("// one\n/// An area_of all.\npub fn area_of() -> area {}\n");
        let place = |name: &str, range: Range| name_place(&Symbol { range: Some(range), ..symbol(name, "", SymbolKind::FUNCTION) }, &text);
        let whole = Range::new(Position::new(2, 0), Position::new(2, 27));
        assert_eq!(place("area_of", whole), Some(Position::new(2, 7)));
        assert_eq!(place("Shape::area_of(x)", whole), Some(Position::new(2, 7)));
        // Not the start of another name.
        assert_eq!(place("area", whole), Some(Position::new(2, 20)));
        assert_eq!(place("other", whole), None);
    }

    #[test]
    fn what_a_name_is_in_counts() {
        assert_eq!(names("Circle::area"), ["shapes::Circle area"]);
        assert_eq!(names("sh.cir.ar"), ["shapes::Circle area"]);
        assert_eq!(names("shapes::area"), ["shapes::Circle area", "shapes area_of"]);
        assert_eq!(Pattern::new("Circle::ar ea*").unwrap().query(), "area");
        assert_eq!(Pattern::new("shapes::").unwrap().query(), "shapes");
    }

    #[test]
    fn only_a_scope_s_files() {
        let mut found = Pattern::new("area").unwrap().matching(Vec::new(), vec![symbol("area", "", SymbolKind::FUNCTION)]);
        let path = found[0].symbol.path.clone();
        keep_listed(&mut found, &["/p/x".into(), path]);
        assert_eq!(found.len(), 1);
        keep_listed(&mut found, &["/p/x".into()]);
        assert!(found.is_empty());
    }
}
