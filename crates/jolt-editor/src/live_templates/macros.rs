// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/MacroParser.java
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/VariableNode.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/macro (the macros)
// - java/java-impl/src/com/intellij/codeInsight/template/macro (those listed in `Semantic`)
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/liveTemplates (the same)

//! The expressions of live templates' variables: texts, other variables and macros. IntelliJ's macros for Java and Python ask
//! their indexes; here they know of a variable what its declaration says.

use jolt_syntax::{Owners, Variable};
use regex::Regex;

use super::names::{decapitalized, element_name, is_free, suggested, words};
use crate::Document;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expression {
    Constant(String),
    /// A variable, or a value for it while it says nothing.
    Variable(String, Option<Box<Expression>>),
    Macro(Macro, Vec<Expression>),
}

macro_rules! macros {
    ($($variant:ident $name:literal $shown:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Macro { $($variant),* }

        /// The macros by name, with how each is listed.
        const MACROS: &[(Macro, &str, &str)] = &[$((Macro::$variant, $name, $shown)),*];
    };
}

macros! {
    ArrayVariable "arrayVariable" "arrayVariable()",
    BlockCommentEnd "blockCommentEnd" "blockCommentEnd()",
    BlockCommentStart "blockCommentStart" "blockCommentStart()",
    CamelCase "camelCase" "camelCase(String)",
    Capitalize "capitalize" "capitalize(String)",
    CapitalizeAndUnderscore "capitalizeAndUnderscore" "capitalizeAndUnderscore(String)",
    CastToLeftSideType "castToLeftSideType" "castToLeftSideType()",
    ClassName "className" "className()",
    Clipboard "clipboard" "clipboard()",
    CollectionElementName "collectionElementName" "collectionElementName()",
    CommentEnd "commentEnd" "commentEnd()",
    CommentStart "commentStart" "commentStart()",
    Complete "complete" "complete()",
    CompleteSmart "completeSmart" "completeSmart()",
    ComponentTypeOf "componentTypeOf" "componentTypeOf(Array)",
    Concat "concat" "concat(expressions...)",
    Date "date" "date(format)",
    Decapitalize "decapitalize" "decapitalize(String)",
    Enum "enum" "enum(...)",
    EscapeString "escapeString" "escapeString(String)",
    ExpectedType "expectedType" "expectedType()",
    FileName "fileName" "fileName()",
    FileNameWithoutExtension "fileNameWithoutExtension" "fileNameWithoutExtension()",
    FilePath "filePath" "filePath()",
    FirstWord "firstWord" "firstWord(String)",
    GuessElementType "guessElementType" "guessElementType(Container)",
    IterableComponentType "iterableComponentType" "iterableComponentType(ArrayOrIterable)",
    IterableVariable "iterableVariable" "iterableVariable()",
    LineCommentStart "lineCommentStart" "lineCommentStart()",
    LineNumber "lineNumber" "lineNumber()",
    LowercaseAndDash "lowercaseAndDash" "lowercaseAndDash(String)",
    MethodName "methodName" "methodName()",
    MethodParameters "methodParameters" "methodParameters()",
    ParameterInfo "parameterInfo" "parameterInfo()",
    PyClassName "pyClassName" "pyClassName()",
    PyFunctionName "pyFunctionName" "pyFunctionName()",
    PyIterableVariable "pyIterableVariable" "pyIterableVariable()",
    PyVerSpecificSuperSignature "pyVerSpecificSuperSignature" "pyVerSpecificSuperSignature()",
    RegularExpression "regularExpression" "regularExpression(String, Pattern, Replacement)",
    RightSideType "rightSideType" "rightSideType()",
    SnakeCase "snakeCase" "snakeCase(String)",
    SpaceSeparated "spaceSeparated" "spaceSeparated(String)",
    SpacesToUnderscores "spacesToUnderscores" "spacesToUnderscores(String)",
    SubstringBefore "substringBefore" "substringBefore(String, Delimiter)",
    Subtypes "subtypes" "subtypes(TYPE)",
    SuggestFirstVariableName "suggestFirstVariableName" "suggestFirstVariableName(TYPE)",
    SuggestIndexName "suggestIndexName" "suggestIndexName()",
    SuggestVariableName "suggestVariableName" "suggestVariableName()",
    Time "time" "time(format)",
    TypeOfVariable "typeOfVariable" "typeOfVariable(VAR)",
    TypeParameterOf "typeParameterOf" "typeParameterOf(VAR[, n])",
    UnderscoresToCamelCase "underscoresToCamelCase" "underscoresToCamelCase(String)",
    UnderscoresToSpaces "underscoresToSpaces" "underscoresToSpaces(String)",
    User "user" "user()",
    VariableOfType "variableOfType" "variableOfType(Type)",
}

/// The macros that only code has something for (`isAcceptableInContext` with `JavaCodeContextType`), here that of any language
/// with Java's contexts.
const OF_CODE: [&str; 18] = [
    "castToLeftSideType",
    "className",
    "componentTypeOf",
    "expectedType",
    "guessElementType",
    "iterableComponentType",
    "iterableVariable",
    "methodName",
    "methodParameters",
    "parameterInfo",
    "rightSideType",
    "subtypes",
    "suggestFirstVariableName",
    "suggestIndexName",
    "suggestVariableName",
    "typeOfVariable",
    "typeParameterOf",
    "variableOfType",
];
/// Those with `PythonTemplateContextType`.
const OF_PYTHON: [&str; 5] =
    ["collectionElementName", "pyClassName", "pyFunctionName", "pyIterableVariable", "pyVerSpecificSuperSignature"];

/// How the macros are listed where one can be picked for a template with these contexts.
pub fn macro_names(contexts: &[&str]) -> Vec<&'static str> {
    let accepts = |name: &str| {
        contexts.is_empty()
            || if OF_CODE.contains(&name) {
                contexts.iter().any(|id| super::contexts::has_parts_of_java(id))
            } else {
                !OF_PYTHON.contains(&name) || contexts.iter().any(|id| id.starts_with("Python"))
            }
    };
    let mut names: Vec<_> = MACROS.iter().filter(|(_, name, _)| accepts(name)).map(|(_, _, shown)| *shown).collect();
    names.sort_unstable();
    names
}

/// What a template finds where it goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Surroundings {
    /// The nearest first.
    pub declared: Vec<Variable>,
    pub owners: Owners,
    pub selection: Option<String>,
    pub clipboard: String,
    pub path: jolt_util::machine_path::MachinePathBuf,
    pub line: usize,
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
}

/// A variable's place in the text of a template, as it is so far.
pub(crate) struct At<'a> {
    pub surroundings: &'a Surroundings,
    pub text: &'a str,
    /// Bytes of the text.
    pub place: std::ops::Range<usize>,
    pub value: &'a dyn Fn(&str) -> Option<String>,
}

struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn skip(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, sign: char) -> bool {
        let found = self.rest.strip_prefix(sign);
        self.rest = found.unwrap_or(self.rest);
        self.skip();
        found.is_some()
    }

    /// `parseMacro`.
    fn expression(&mut self) -> Expression {
        if let Some(rest) = self.rest.strip_prefix('"') {
            let mut text = String::new();
            let mut chars = rest.char_indices();
            let mut end = rest.len();
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        end = at + 1;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some((_, 'n')) => text.push('\n'),
                        Some((_, 't')) => text.push('\t'),
                        Some((_, 'f')) => text.push('\u{c}'),
                        Some((_, c)) => text.push(c),
                        None => {}
                    },
                    c => text.push(c),
                }
            }
            self.rest = &rest[end..];
            self.skip();
            return Expression::Constant(text);
        }
        let end = self.rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if name.is_empty() {
            self.rest = self.rest.chars().next().map_or("", |c| &self.rest[c.len_utf8()..]);
            self.skip();
            return Expression::Constant(String::new());
        }
        self.rest = rest;
        self.skip();
        let Some((found, ..)) = MACROS.iter().find(|(_, other, _)| *other == name) else {
            let value = self.eat('=').then(|| Box::new(self.expression()));
            return Expression::Variable(name.to_owned(), value);
        };
        let mut parameters = Vec::new();
        if self.eat('(') {
            while !self.rest.is_empty() && !self.rest.starts_with(')') {
                parameters.push(self.expression());
                if !self.eat(',') {
                    break;
                }
            }
            self.eat(')');
        }
        Expression::Macro(*found, parameters)
    }
}

/// `StringUtil.capitalize`.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// `NameUtil.splitWords`.
fn split(text: &str, separator: &str, case: impl Fn(&str) -> String) -> String {
    words(text).iter().map(|word| case(word)).collect::<Vec<_>>().join(separator)
}

/// `SimpleDateFormat` of now; without a pattern the short form.
fn moment(pattern: Option<String>, short: &str) -> String {
    let now = chrono::Local::now();
    let Some(pattern) = pattern else { return now.format(short).to_string() };
    let chars: Vec<char> = pattern.chars().collect();
    let (mut text, mut at) = (String::new(), 0);
    while at < chars.len() {
        let char = chars[at];
        if char == '\'' {
            let end = chars[at + 1..].iter().position(|c| *c == '\'').map_or(chars.len(), |end| at + 1 + end);
            if end == at + 1 {
                text.push('\'')
            } else {
                text.extend(&chars[at + 1..end])
            }
            at = end + 1;
            continue;
        }
        let count = chars[at..].iter().take_while(|c| **c == char).count();
        at += count;
        let number = |format: &str| {
            let number = now.format(format).to_string();
            format!("{:0>count$}", number.trim_start_matches('0'))
        };
        text += &match char {
            'y' | 'Y' if count == 2 => now.format("%y").to_string(),
            'y' | 'Y' => now.format("%Y").to_string(),
            'M' | 'L' if count >= 4 => now.format("%B").to_string(),
            'M' | 'L' if count == 3 => now.format("%b").to_string(),
            'M' | 'L' => number("%m"),
            'd' => number("%d"),
            'D' => number("%j"),
            'H' => number("%H"),
            'h' | 'K' => number("%I"),
            'm' => number("%M"),
            's' => number("%S"),
            'S' => number("%3f"),
            'w' => number("%V"),
            'u' => now.format("%u").to_string(),
            'E' if count >= 4 => now.format("%A").to_string(),
            'E' => now.format("%a").to_string(),
            'a' => now.format("%p").to_string(),
            'Z' => now.format("%z").to_string(),
            'X' => now.format(if count >= 3 { "%:z" } else { "%z" }).to_string(),
            'z' => now.format("%Z").to_string(),
            char => std::iter::repeat_n(char, count).collect(),
        };
    }
    text
}

/// The type of a variable, by its declaration or by the value it starts with.
fn sort_of(variable: &Variable) -> Option<String> {
    let created = || {
        let value = variable.value.as_deref()?.strip_prefix("new ")?;
        let end = value.find('(').or_else(|| value.find('{'))?;
        Some(value[..end].trim().to_owned()).filter(|sort| !sort.ends_with("<>"))
    };
    match variable.sort.as_deref() {
        Some("var") | None => created(),
        Some(sort) => Some(sort.split_whitespace().collect::<Vec<_>>().join(" ")),
    }
}

/// A type's name without its package and its parameters.
fn bare(sort: &str) -> &str {
    let sort = sort.trim_start_matches(['&', '*', ' ']);
    let sort = sort.strip_prefix("mut ").unwrap_or(sort);
    let end = sort.find(['<', '[', '(']).unwrap_or(sort.len());
    sort[..end].rsplit(['.', ':']).next().unwrap_or_default().trim()
}

fn parameters(sort: &str) -> Vec<String> {
    let Some((start, end)) = sort.find('<').zip(sort.rfind('>')).filter(|(start, end)| start < end) else { return Vec::new() };
    let (mut found, mut depth) = (vec![String::new()], 0);
    for c in sort[start + 1..end].chars() {
        depth += i32::from(c == '<') - i32::from(c == '>');
        if c == ',' && depth == 0 {
            found.push(String::new());
        } else if let Some(last) = found.last_mut() {
            last.push(c);
        }
    }
    let bound = |sort: String| {
        let sort = sort.trim();
        sort.strip_prefix("? extends ").or(sort.strip_prefix("? super ")).unwrap_or(sort).to_owned()
    };
    found.into_iter().map(bound).map(|sort| if sort == "?" { "Object".to_owned() } else { sort }).collect()
}

const LISTS: &str = "List ArrayList LinkedList Vector Stack CopyOnWriteArrayList IList";
const COLLECTIONS: &str = "Collection Set SortedSet NavigableSet HashSet LinkedHashSet TreeSet EnumSet Queue Deque BlockingQueue ArrayDeque \
    PriorityQueue LinkedBlockingQueue ArrayBlockingQueue ConcurrentLinkedQueue ConcurrentLinkedDeque CopyOnWriteArraySet \
    ConcurrentSkipListSet SequencedCollection SequencedSet";
/// What other languages go through.
const ITERABLES: &str = "Iterable IEnumerable ICollection IReadOnlyList IReadOnlyCollection ISet Dictionary IDictionary Array ReadonlyArray \
    ReadonlySet Vec VecDeque BTreeSet BTreeMap HashMap BinaryHeap vector array set map unordered_map unordered_set deque list dict tuple \
    frozenset Sequence Iterator Generator Mapping";
const MAPS: &str = "Map HashMap TreeMap LinkedHashMap SortedMap NavigableMap ConcurrentMap ConcurrentHashMap WeakHashMap IdentityHashMap EnumMap \
    Hashtable Properties SequencedMap";

fn is_one_of(name: &str, of: &str) -> bool {
    of.split_whitespace().any(|other| other == name)
}

/// Whether a value of a type is one of another, for the types that the bundled templates ask for.
fn is_a(sort: &str, wanted: &str) -> bool {
    const PRIMITIVES: &str = "int long double float byte short char boolean";
    let (name, wanted) = (bare(sort), wanted.rsplit('.').next().unwrap_or_default());
    let is_array = sort.ends_with("[]");
    match wanted {
        "" => true,
        "Object" => is_array || !is_one_of(name, PRIMITIVES),
        _ if is_array => false,
        "double" => is_one_of(name, PRIMITIVES) && name != "boolean",
        "List" => is_one_of(name, LISTS),
        "Collection" => is_one_of(name, LISTS) || is_one_of(name, COLLECTIONS),
        "Map" => is_one_of(name, MAPS),
        "Iterator" => is_one_of(name, "Iterator ListIterator"),
        "ReadWriteLock" => is_one_of(name, "ReadWriteLock ReentrantReadWriteLock"),
        wanted => name == wanted,
    }
}

/// The type of what an array or a collection has in it. Of a map there are its entries.
fn element_of(sort: &str) -> Option<String> {
    if let Some(element) = sort.strip_suffix("[]") {
        return Some(element.trim_end().to_owned());
    }
    let is_known = is_one_of(bare(sort), LISTS) || is_one_of(bare(sort), COLLECTIONS) || is_one_of(bare(sort), ITERABLES);
    parameters(sort).into_iter().next().filter(|_| is_known || is_a(sort, "Iterator") || bare(sort) == "Enumeration")
}

fn is_iterable(variable: &Variable) -> bool {
    let is_list = |sort: &String| {
        let sort = sort.trim_start_matches(['&', ' ']);
        let sort = sort.strip_prefix("mut ").unwrap_or(sort);
        sort.ends_with(']') && !sort.contains('<')
            || sort.starts_with('[')
            || sort.starts_with("map[")
            || is_one_of(bare(sort), LISTS)
            || is_one_of(bare(sort), COLLECTIONS)
            || is_one_of(bare(sort), ITERABLES)
    };
    variable.is_list || sort_of(variable).as_ref().is_some_and(is_list)
}

/// `StringUtil.escapeStringCharacters`.
fn with_escapes(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            '"' | '\\' => escaped.extend(['\\', c]),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The name a text starts with, which can have dots in it.
fn first_name(text: &str) -> &str {
    let text = text.trim_start();
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).next().unwrap_or_default()
}

impl At<'_> {
    fn sort(&self, name: &str) -> Option<String> {
        let own = || {
            // What the template itself declares before.
            let is_name = |at: &usize| {
                let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
                let after = &self.text[at + name.len()..];
                !self.text[..*at].ends_with(is_part) && (after.starts_with(" =") || after.starts_with(" :"))
            };
            let at = self.text[..self.place.start].match_indices(name).map(|(at, _)| at).find(is_name)?;
            self.sort_before(at)
        };
        let declared = self.surroundings.declared.iter().find(|variable| variable.name == name);
        if name.is_empty() { None } else { declared.map_or_else(own, sort_of) }
    }

    fn taken(&self) -> Vec<String> {
        self.surroundings.declared.iter().map(|variable| variable.name.clone()).collect()
    }

    fn named(&self, is_wanted: impl Fn(&Variable) -> bool) -> Vec<String> {
        self.surroundings.declared.iter().filter(|variable| is_wanted(variable)).map(|variable| variable.name.clone()).collect()
    }

    /// The type that is written before a place.
    fn sort_before(&self, at: usize) -> Option<String> {
        let before = self.text[..at].trim_end();
        let mut depth = 0;
        let start = before.char_indices().rev().find(|(_, c)| {
            depth += i32::from(*c == '>') - i32::from(*c == '<');
            depth == 0 && !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '[' | ']' | '<' | '>'))
        });
        let sort = &before[start.map_or(0, |(at, c)| at + c.len_utf8())..];
        (sort.starts_with(char::is_alphabetic) && before.len() < at).then(|| sort.to_owned())
    }

    /// What is after the `=`, `:` or `in` behind a declared name that starts at the end of `after`, and whether that is gone
    /// through.
    fn source<'b>(&self, after: &'b str) -> Option<(&'b str, bool)> {
        let after = after.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').trim_start();
        let passed = after.strip_prefix(':').or(after.strip_prefix("in ")).or(after.strip_prefix("of "));
        let source = passed.or_else(|| after.strip_prefix('='))?.trim_start();
        // A cast.
        let source = source.strip_prefix('(').and_then(|cast| Some(&cast[cast.find(") ")? + 2..])).unwrap_or(source);
        Some((source, passed.is_some()))
    }

    /// What `next()` or the like gives of a variable, by a line such as `Type name = it.next()`.
    fn sort_of_source(&self, after: &str) -> Option<String> {
        let (source, _) = self.source(after)?;
        let name = first_name(source);
        let sort = self.sort(name)?;
        let call = source[name.len()..].trim_start_matches('.');
        if call.starts_with("iterator(") {
            return element_of(&sort).map(|element| format!("java.util.Iterator<{element}>"));
        }
        ["next", "get(", "["].iter().any(|start| call.starts_with(start)).then(|| element_of(&sort)).flatten()
    }

    /// The names to suggest for a variable that is declared at the place.
    fn variable_names(&self) -> Vec<String> {
        let sort = self.sort_before(self.place.start);
        let source = self.source(&self.text[self.place.start..]);
        let collection = source.and_then(|(source, passed)| {
            let end = source.find(['[', ';', '\n']).unwrap_or(source.len());
            let name = first_name(source);
            let is_part = ["[", ".get(", ".next", ".nextElement("].iter().any(|part| source[name.len()..].starts_with(part));
            // What is gone through ends with the bracket around it.
            let whole = source[..end].trim_end_matches(['{', ' ']).strip_suffix(')').unwrap_or(&source[..end]);
            if passed { Some(whole) } else { is_part.then_some(name) }
        });
        let mut names = suggested(sort.as_deref(), collection, &self.taken());
        // What gives it is called after it.
        let called = source.filter(|(_, passed)| !passed).and_then(|(source, _)| {
            let call = source[..source.find('(')?].rsplit('.').next()?;
            call.strip_prefix("get").filter(|name| name.starts_with(char::is_uppercase)).map(decapitalized)
        });
        if let Some(name) = called.filter(|name| is_free(name, &self.taken())) {
            names.retain(|other| *other != name);
            names.insert(0, name);
        }
        names
    }

    /// The names of what is of a type, with what else can be written for any value.
    fn of_type(&self, wanted: &str) -> Vec<String> {
        let mut names = self.named(|variable| sort_of(variable).is_none_or(|sort| is_a(&sort, wanted)));
        if wanted.is_empty() {
            names.extend(["true", "false", "this"].map(str::to_owned));
        }
        names
    }
}

impl Expression {
    pub fn parse(source: &str) -> Self {
        let source = source.trim();
        if source.is_empty() { Self::Constant(String::new()) } else { Reader { rest: source }.expression() }
    }

    /// Whether it reads a variable.
    pub fn uses(&self, name: &str) -> bool {
        match self {
            Self::Constant(_) => false,
            Self::Variable(other, value) => other == name || value.as_ref().is_some_and(|value| value.uses(name)),
            Self::Macro(_, parameters) => parameters.iter().any(|parameter| parameter.uses(name)),
        }
    }

    /// Whether its value depends on nothing.
    pub fn is_constant(&self) -> bool {
        matches!(self, Self::Constant(_))
    }

    /// Whether its value follows another's while that is typed, not only once Tab leaves it (`calculateQuickResult`).
    pub fn is_quick(&self) -> bool {
        use Macro::*;
        match self {
            Self::Constant(_) => true,
            Self::Variable(_, value) => value.as_ref().is_none_or(|value| value.is_quick()),
            Self::Macro(which, parameters) => {
                let is_semantic = matches!(
                    which,
                    ArrayVariable
                        | CastToLeftSideType
                        | ComponentTypeOf
                        | ExpectedType
                        | GuessElementType
                        | IterableComponentType
                        | IterableVariable
                        | PyIterableVariable
                        | RightSideType
                        | Subtypes
                        | SuggestFirstVariableName
                        | SuggestVariableName
                        | TypeOfVariable
                        | TypeParameterOf
                        | VariableOfType
                );
                !is_semantic && parameters.iter().all(Self::is_quick)
            }
        }
    }

    /// Whether it asks for suggestions when its place is reached.
    pub fn completes(&self) -> bool {
        matches!(self, Self::Macro(Macro::Complete | Macro::CompleteSmart, _))
    }

    /// Something called like a macro that is none.
    #[cfg(test)]
    pub fn unknown_macro(&self) -> Option<&str> {
        match self {
            Self::Constant(_) => None,
            Self::Variable(name, _) => name.starts_with(char::is_lowercase).then_some(name),
            Self::Macro(_, parameters) => parameters.iter().find_map(Self::unknown_macro),
        }
    }

    /// `calculateResult`.
    pub fn value(&self, at: &At) -> Option<String> {
        match self {
            Self::Constant(text) => Some(text.clone()),
            Self::Variable(name, initial) => {
                let value = (at.value)(name).filter(|value| !value.is_empty() || initial.is_none());
                value.or_else(|| initial.as_ref()?.value(at))
            }
            Self::Macro(which, parameters) => which.value(parameters, at),
        }
    }

    /// `calculateLookupItems`: what else it could say. One thing alone is no choice, except of `enum`.
    pub fn choices(&self, at: &At) -> Vec<String> {
        let several = |names: Vec<String>| if names.len() > 1 { names } else { Vec::new() };
        let Self::Macro(which, parameters) = self else { return Vec::new() };
        let text = || parameters.first().and_then(|parameter| parameter.value(at)).unwrap_or_default();
        match which {
            Macro::Enum => {
                let mut found: Vec<String> = Vec::new();
                for value in parameters.iter().filter_map(|parameter| parameter.value(at)) {
                    if !found.contains(&value) {
                        found.push(value);
                    }
                }
                found
            }
            Macro::ArrayVariable => several(at.named(|variable| sort_of(variable).is_some_and(|sort| sort.ends_with("[]")))),
            Macro::IterableVariable => several(at.named(is_iterable)),
            Macro::PyIterableVariable => at.named(is_iterable),
            Macro::VariableOfType => several(at.of_type(&text())),
            Macro::SuggestFirstVariableName => {
                several(at.of_type(&text()).into_iter().filter(|name| !matches!(name.as_str(), "true" | "false" | "this")).collect())
            }
            Macro::SuggestVariableName => several(at.variable_names()),
            Macro::CollectionElementName => {
                let name = self.value(at).unwrap_or_default();
                let words: Vec<_> = name.split('_').collect();
                several((0..words.len()).map(|from| words[from..].join("_")).collect())
            }
            _ => Vec::new(),
        }
    }
}

impl Macro {
    fn value(self, parameters: &[Expression], at: &At) -> Option<String> {
        use Macro::*;
        let around = at.surroundings;
        let parameter = |index: usize| parameters.get(index)?.value(at);
        // `getTextResult` with one parameter, for which the selection can stand.
        let text = || parameter(0).or_else(|| around.selection.clone());
        let file = |part: Option<&std::ffi::OsStr>| part.map(|part| part.to_string_lossy().into_owned());
        let comment = |sign: Option<&str>| sign.map(|sign| sign.trim().to_owned());
        let first = |names: Vec<String>| names.into_iter().next();
        Some(match self {
            CamelCase | UnderscoresToCamelCase => {
                let text = text()?;
                let words = if self == CamelCase { words(&text) } else { text.split('_').map(str::to_owned).collect() };
                let word = |(index, word): (usize, &String)| {
                    if index == 0 { word.to_lowercase() } else { capitalized(&word.to_lowercase()) }
                };
                words.iter().enumerate().map(word).collect()
            }
            Capitalize => capitalized(&text()?),
            Decapitalize => decapitalized(&text()?),
            CapitalizeAndUnderscore => split(&text()?, "_", str::to_uppercase),
            SnakeCase => split(&text()?, "_", str::to_lowercase),
            LowercaseAndDash => split(&text()?, "-", str::to_lowercase),
            SpaceSeparated => split(&text()?, " ", str::to_owned),
            SpacesToUnderscores => text()?.replace(' ', "_"),
            UnderscoresToSpaces => text()?.replace('_', " "),
            FirstWord => parameter(0)?.split(' ').next()?.to_owned(),
            EscapeString => with_escapes(&parameter(0)?),
            SubstringBefore => {
                let (text, delimiter) = (parameter(0)?, parameter(1)?);
                text.find(&delimiter).map(|at| text[..at].to_owned()).unwrap_or_default()
            }
            RegularExpression => {
                let (text, pattern, by) = (parameter(0)?, parameter(1)?, parameter(2)?);
                // `$1a` is a group and a letter in Java.
                let by = Regex::new(r"\$(\d)").ok()?.replace_all(&by, "$${$1}").into_owned();
                Regex::new(&pattern).ok()?.replace_all(&text, by.as_str()).into_owned()
            }
            Concat => {
                let all: String = parameters.iter().filter_map(|parameter| parameter.value(at)).collect();
                return Some(all).filter(|all| !all.is_empty());
            }
            Enum => return parameter(0),
            Clipboard => around.clipboard.clone(),
            Date => moment(parameter(0), "%d/%m/%Y"),
            Time => moment(parameter(0), "%H:%M"),
            User => std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default(),
            LineNumber => (around.line + 1 + at.text[..at.place.start].matches('\n').count()).to_string(),
            FileName => return file(around.path.file_name()),
            FileNameWithoutExtension => return file(around.path.file_stem()),
            FilePath => around.path.to_string_lossy().into_owned(),
            LineCommentStart => return comment(around.line_comment),
            BlockCommentStart => return comment(around.block_comment.map(|(start, _)| start)),
            BlockCommentEnd => return comment(around.block_comment.map(|(_, end)| end)),
            CommentStart => return comment(around.line_comment.or(around.block_comment.map(|(start, _)| start))),
            CommentEnd => return comment(if around.line_comment.is_some() { Some("") } else { around.block_comment.map(|(_, end)| end) }),
            // They do something when their place is reached.
            Complete | CompleteSmart => String::new(),
            ClassName | PyClassName => return around.owners.class.clone(),
            MethodName | PyFunctionName => return around.owners.function.clone(),
            MethodParameters => around.owners.parameters.join(", "),
            ParameterInfo => {
                let shown = |name: &String| {
                    let depth = at.sort(name).map_or(0, |sort| sort.matches("[]").count() + usize::from(sort.ends_with("...")));
                    let value = match depth {
                        0 => name.clone(),
                        1 => format!("java.util.Arrays.toString({name})"),
                        _ => format!("java.util.Arrays.deepToString({name})"),
                    };
                    format!("{name} = \" + {value}")
                };
                let all: Vec<_> = around.owners.parameters.iter().map(shown).collect();
                if all.is_empty() { String::new() } else { format!("\"{}", all.join(" + \", ")) }
            }
            PyVerSpecificSuperSignature => String::new(),
            CollectionElementName => return element_name(&parameter(0)?).filter(|name| is_free(name, &[])),
            SuggestIndexName => {
                let taken = at.taken();
                return ('i'..='z').map(String::from).find(|name| !taken.contains(name));
            }
            SuggestVariableName => return first(at.variable_names()),
            ArrayVariable => return first(at.named(|variable| sort_of(variable).is_some_and(|sort| sort.ends_with("[]")))),
            IterableVariable | PyIterableVariable => return first(at.named(is_iterable)),
            VariableOfType => return first(at.of_type(&parameter(0)?)),
            SuggestFirstVariableName => {
                return at.of_type(&parameter(0)?).into_iter().find(|name| !matches!(name.as_str(), "true" | "false" | "this"));
            }
            ComponentTypeOf => return at.sort(&parameter(0)?)?.strip_suffix("[]").map(str::to_owned),
            GuessElementType | IterableComponentType => return element_of(&at.sort(&parameter(0)?)?),
            TypeParameterOf => {
                let index = parameter(1).and_then(|index| index.parse().ok()).unwrap_or(0);
                return parameters_of(&at.sort(&parameter(0)?)?, index);
            }
            TypeOfVariable => return at.sort(&parameter(0)?),
            Subtypes => return parameter(0),
            RightSideType => {
                // The place is a type, before the name of what is declared.
                let after = at.text[at.place.end..].trim_start();
                return at.sort_of_source(after);
            }
            CastToLeftSideType => {
                let before = at.text[..at.place.start].trim_end().strip_suffix('=')?.trim_end();
                let name =
                    before.len() - before.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').map(char::len_utf8).sum::<usize>();
                let wanted = at.sort_before(name)?;
                let known = at.sort_of_source(&at.text[name..]);
                let is_needed =
                    !matches!(wanted.as_str(), "Object" | "java.lang.Object" | "var") && known.is_none_or(|known| known != wanted);
                if is_needed { format!("({wanted}) ") } else { String::new() }
            }
            ExpectedType => return None,
        })
    }
}

fn parameters_of(sort: &str, index: usize) -> Option<String> {
    parameters(sort).into_iter().nth(index)
}

impl Surroundings {
    /// What is around a place of a document.
    pub fn new(doc: &Document, at: usize) -> Self {
        let mut found = Self {
            path: doc.path().map(jolt_util::machine_path::MachinePath::to_path_buf).unwrap_or_default(),
            line: doc.position_of(at).0,
            ..Self::default()
        };
        if let Some(syntax) = doc.syntax() {
            let byte = doc.rope().char_to_byte(at);
            let typing = syntax.language().typing();
            (found.line_comment, found.block_comment) = (typing.line_comment, typing.block_comment);
            (found.declared, found.owners) = (syntax.declared(doc.rope(), byte), syntax.owners(doc.rope(), byte));
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(source: &str) -> Option<String> {
        let around = Surroundings {
            path: "/a/some_file.rs".into(),
            line: 4,
            line_comment: Some("// "),
            selection: Some("picked".into()),
            ..Surroundings::default()
        };
        let of = |name: &str| (name == "A").then(|| "fooBar_baz qux".to_owned());
        Expression::parse(source).value(&At { surroundings: &around, text: "a\nb", place: 2..2, value: &of })
    }

    #[test]
    fn expressions() {
        let show = |source| format!("{:?}", Expression::parse(source)).replace("Constant", "");
        assert_eq!(show(r#""a\"\n""#), r#"("a\"\n")"#);
        assert_eq!(show("concat( A , \"b\" )"), r#"Macro(Concat, [Variable("A", None), ("b")])"#);
        assert_eq!(show("A = \"x\""), r#"Variable("A", Some(("x")))"#);
        assert_eq!(show("date"), "Macro(Date, [])");
        assert_eq!(show(""), r#"("")"#);
        assert_eq!(show("escapeString(firstWord(A)"), r#"Macro(EscapeString, [Macro(FirstWord, [Variable("A", None)])])"#);
    }

    #[test]
    fn texts() {
        for (source, expected) in [
            ("camelCase(A)", "fooBarBazQux"),
            ("snakeCase(A)", "foo_bar_baz_qux"),
            ("capitalizeAndUnderscore(A)", "FOO_BAR_BAZ_QUX"),
            ("lowercaseAndDash(A)", "foo-bar-baz-qux"),
            ("spacesToUnderscores(A)", "fooBar_baz_qux"),
            ("underscoresToCamelCase(\"a_bc_d\")", "aBcD"),
            ("capitalize(A)", "FooBar_baz qux"),
            ("firstWord(A)", "fooBar_baz"),
            ("substringBefore(A, \"_\")", "fooBar"),
            ("regularExpression(A, \"(o+)B\", \"<$1>\")", "f<oo>ar_baz qux"),
            ("concat(\"a\", A, \"!\")", "afooBar_baz qux!"),
            ("capitalize()", "Picked"),
            ("enum(\"x\",\"y\")", "x"),
            ("fileName()", "some_file.rs"),
            ("fileNameWithoutExtension()", "some_file"),
            ("lineNumber()", "6"),
            ("commentStart()", "//"),
            ("commentEnd()", ""),
        ] {
            assert_eq!(value(source).as_deref(), Some(expected), "{source}");
        }
        assert_eq!(value("B"), None);
        assert_eq!(value("B=\"x\"").as_deref(), Some("x"));
        assert_eq!(value("date(\"yyyy 'of' y\")").unwrap().len(), 12);
    }

    #[test]
    fn types() {
        assert_eq!(parameters("Map<String, List<A, B>>"), ["String", "List<A, B>"]);
        assert_eq!(element_of("java.util.List<? extends A>").as_deref(), Some("A"));
        assert_eq!(element_of("int[][]").as_deref(), Some("int[]"));
        assert_eq!(element_of("String"), None);
        assert!(is_a("java.util.ArrayList<String>", "java.util.List"));
        assert!(!is_a("int", "java.lang.Object"));
        assert!(!is_a("String[]", "java.lang.String"));
    }
}
