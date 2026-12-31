//! The bundled languages: their grammars, the files they are for and their highlighting rules.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::OnceLock;

use tree_sitter::Query;
use tree_sitter_language::LanguageFn;

use crate::keys::{self, Keys};

pub struct Language {
    pub name: &'static str,
    /// The names embedding texts use for it (a Markdown fence's info string), other than `name`.
    aliases: &'static [&'static str],
    extensions: &'static [&'static str],
    file_names: &'static [&'static str],
    grammar: LanguageFn,
    /// The grammar's own rules, and Jolt's, which go before them.
    highlights: &'static [&'static str],
    ours: &'static [&'static str],
    injections: &'static str,
    config: OnceLock<Option<Config>>,
}

/// A language's compiled rules.
pub(crate) struct Config {
    pub language: tree_sitter::Language,
    pub highlights: Query,
    /// The keys of `highlights`' captures, by index.
    pub keys: Vec<Option<CaptureKeys>>,
    pub injections: Option<Query>,
}

#[derive(Clone, Copy)]
pub(crate) struct CaptureKeys {
    pub keys: Keys,
    /// Whether they go over those of what it is in.
    pub is_layered: bool,
    /// Whether those of what is in it go over them.
    pub is_ground: bool,
    pub is_bare: bool,
}

impl CaptureKeys {
    pub fn of(language: &str, capture: &str) -> Option<Self> {
        let (is_layered, is_ground) = (keys::is_layered(language, capture), keys::is_ground(language, capture));
        Some(Self { keys: keys::keys(language, capture)?, is_layered, is_ground, is_bare: keys::is_bare(capture) })
    }

    /// Those that go in the place of what they are in.
    pub fn plain(keys: Keys) -> Self {
        Self { keys, is_layered: false, is_ground: false, is_bare: false }
    }
}

/// The signs with keys of their own, for whichever of them a grammar has.
const SIGNS: &[(&str, &str)] = &[
    ("(", "punctuation.parenthesis"),
    (")", "punctuation.parenthesis"),
    ("[", "punctuation.bracket"),
    ("]", "punctuation.bracket"),
    ("{", "punctuation.brace"),
    ("}", "punctuation.brace"),
    (",", "punctuation.comma"),
    (";", "punctuation.semicolon"),
    (".", "punctuation.dot"),
];

macro_rules! ours {
    ($name:literal) => {
        include_str!(concat!("../queries/", $name, ".scm"))
    };
}

const fn language(name: &'static str, grammar: LanguageFn, highlights: &'static [&'static str], ours: &'static [&'static str]) -> Language {
    Language { name, aliases: &[], extensions: &[], file_names: &[], grammar, highlights, ours, injections: "", config: OnceLock::new() }
}

/// Those of IntelliJ's XML type and its project files, SVG, and those of .NET, Apple and Qt.
pub const XML_EXTENSIONS: &[&str] = &[
    "xml",
    "xsd",
    "xsl",
    "xslt",
    "ant",
    "fxml",
    "jhm",
    "jnlp",
    "jrxml",
    "pom",
    "rng",
    "tld",
    "wsdl",
    "xul",
    "iml",
    "ipr",
    "iws",
    "svg",
    "xaml",
    "axaml",
    "csproj",
    "fsproj",
    "vbproj",
    "vcxproj",
    "props",
    "targets",
    "nuspec",
    "resx",
    "plist",
    "storyboard",
    "xib",
    "entitlements",
    "qrc",
    "ui",
    "rss",
    "atom",
    "opml",
    "kml",
    "gpx",
];
static LANGUAGES: [Language; 22] = [
    language("rust", tree_sitter_rust::LANGUAGE, &[tree_sitter_rust::HIGHLIGHTS_QUERY], &[ours!("rust")])
        .aliases(&["rs"])
        .extensions(&["rs"]),
    language("c", tree_sitter_c::LANGUAGE, &[tree_sitter_c::HIGHLIGHT_QUERY], &[ours!("c")]).extensions(&["c"]),
    // Also for headers, which may be of either: its grammar reads C as well, apart from names such as `class`.
    language(
        "cpp",
        tree_sitter_cpp::LANGUAGE,
        &[tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY],
        &[ours!("c"), ours!("cpp")],
    )
    .aliases(&["c++"])
    .extensions(&["cpp", "cc", "cxx", "c++", "h", "hpp", "hh", "hxx", "h++", "inl", "ipp", "tpp", "cppm", "ixx"]),
    language("python", tree_sitter_python::LANGUAGE, &[tree_sitter_python::HIGHLIGHTS_QUERY], &[ours!("python")])
        .aliases(&["py", "python3"])
        .extensions(&["py", "pyi", "pyw"]),
    language(
        "javascript",
        tree_sitter_javascript::LANGUAGE,
        &[tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY],
        &[ours!("javascript"), ours!("jsx")],
    )
    .aliases(&["js", "jsx"])
    .extensions(&["js", "mjs", "cjs", "jsx"]),
    language(
        "typescript",
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        &[tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY],
        &[ours!("javascript"), ours!("typescript")],
    )
    .aliases(&["ts"])
    .extensions(&["ts", "mts", "cts"]),
    language(
        "tsx",
        tree_sitter_typescript::LANGUAGE_TSX,
        &[tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY],
        &[ours!("javascript"), ours!("typescript"), ours!("jsx")],
    )
    .extensions(&["tsx"]),
    language("go", tree_sitter_go::LANGUAGE, &[tree_sitter_go::HIGHLIGHTS_QUERY], &[ours!("go")]).aliases(&["golang"]).extensions(&["go"]),
    language("java", tree_sitter_java::LANGUAGE, &[tree_sitter_java::HIGHLIGHTS_QUERY], &[ours!("java")]).extensions(&["java"]),
    // Its colors are its tokens' (`json.rs`).
    language("json", tree_sitter_json::LANGUAGE, &[], &[]).aliases(&["jsonc"]).extensions(&["json", "jsonc", "webmanifest"]).file_names(&[
        ".prettierrc",
        ".eslintrc",
        ".babelrc",
    ]),
    language("toml", tree_sitter_toml_ng::LANGUAGE, &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY], &[ours!("toml")])
        .extensions(&["toml"])
        .file_names(&["Cargo.lock", "poetry.lock", "uv.lock"]),
    language("yaml", tree_sitter_yaml::LANGUAGE, &[tree_sitter_yaml::HIGHLIGHTS_QUERY], &[ours!("yaml")])
        .aliases(&["yml"])
        .extensions(&["yaml", "yml"]),
    language("html", tree_sitter_html::LANGUAGE, &[tree_sitter_html::HIGHLIGHTS_QUERY], &[ours!("html")])
        .extensions(&["html", "htm", "xhtml"])
        .injections(tree_sitter_html::INJECTIONS_QUERY),
    language("xml", tree_sitter_xml::LANGUAGE_XML, &[tree_sitter_xml::XML_HIGHLIGHT_QUERY], &[ours!("xml")])
        .aliases(&["svg", "xsd", "xsl", "xslt"])
        .extensions(XML_EXTENSIONS)
        .file_names(&[
            "web.config",
            "Web.config",
            "app.config",
            "App.config",
            "nuget.config",
            "NuGet.Config",
            "NuGet.config",
            "packages.config",
        ]),
    language("css", tree_sitter_css::LANGUAGE, &[tree_sitter_css::HIGHLIGHTS_QUERY], &[ours!("css")]).extensions(&["css"]),
    language("bash", tree_sitter_bash::LANGUAGE, &[tree_sitter_bash::HIGHLIGHT_QUERY], &[ours!("bash")])
        .aliases(&["sh", "shell", "zsh", "console"])
        .extensions(&["sh", "bash", "zsh"])
        .file_names(&[".bashrc", ".bash_profile", ".profile", ".zshrc", ".zprofile", ".zshenv"]),
    language("ruby", tree_sitter_ruby::LANGUAGE, &[tree_sitter_ruby::HIGHLIGHTS_QUERY], &[ours!("ruby")])
        .aliases(&["rb"])
        .extensions(&["rb", "rake", "gemspec"])
        .file_names(&["Gemfile", "Rakefile", "Podfile"]),
    language("php", tree_sitter_php::LANGUAGE_PHP, &[tree_sitter_php::HIGHLIGHTS_QUERY], &[ours!("php")]).extensions(&["php", "phtml"]),
    language("c_sharp", tree_sitter_c_sharp::LANGUAGE, &[tree_sitter_c_sharp::HIGHLIGHTS_QUERY], &[ours!("c_sharp")])
        .aliases(&["csharp", "cs", "c#"])
        .extensions(&["cs"]),
    language("markdown", tree_sitter_md::LANGUAGE, &[], &[ours!("markdown")])
        .aliases(&["md"])
        .extensions(&["md", "markdown"])
        .injections(tree_sitter_md::INJECTION_QUERY_BLOCK),
    language("markdown_inline", tree_sitter_md::INLINE_LANGUAGE, &[], &[ours!("markdown_inline")])
        .injections(tree_sitter_md::INJECTION_QUERY_INLINE),
    // A Markdown fence's `text`: known, with nothing to highlight.
    language("text", tree_sitter_json::LANGUAGE, &[], &[]),
];

impl Language {
    /// Its name for people.
    pub fn display_name(&self) -> &'static str {
        match self.name {
            "bash" => "Shell Script",
            "c" => "C",
            "c_sharp" => "C#",
            "cpp" => "C++",
            "css" => "CSS",
            "go" => "Go",
            "html" => "HTML",
            "java" => "Java",
            "javascript" => "JavaScript",
            "json" => "JSON",
            "markdown" | "markdown_inline" => "Markdown",
            "php" => "PHP",
            "python" => "Python",
            "ruby" => "Ruby",
            "rust" => "Rust",
            "toml" => "TOML",
            "tsx" => "TypeScript JSX",
            "typescript" => "TypeScript",
            "xml" => "XML",
            "yaml" => "YAML",
            name => name,
        }
    }

    /// The languages whose files have [`crate::Scope`]s.
    pub fn with_scopes() -> impl Iterator<Item = &'static Self> {
        LANGUAGES.iter().filter(|language| language.of_scopes().is_some_and(|other| other.name == language.name))
    }

    /// The language that its scopes are set up by (`StickyLinesLanguageSupport.supportedLang`), if it has any.
    pub fn of_scopes(&self) -> Option<&'static Self> {
        match self.name {
            "bash" | "markdown" | "markdown_inline" | "text" | "toml" => None,
            "tsx" => Self::named("typescript"),
            name => LANGUAGES.iter().find(|language| language.name == name),
        }
    }

    /// The languages whose files have [`crate::Crumb`]s.
    pub fn with_crumbs() -> impl Iterator<Item = &'static Self> {
        LANGUAGES.iter().filter(|language| language.of_crumbs().is_some_and(|other| other.name == language.name))
    }

    /// The language that its crumbs are set up by (`BreadcrumbsUtilEx.findLanguageWithBreadcrumbSettings`), if it has any.
    pub fn of_crumbs(&self) -> Option<&'static Self> {
        if self.name == "markdown" { Self::named(self.name) } else { self.of_scopes() }
    }

    const fn aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    const fn extensions(mut self, extensions: &'static [&'static str]) -> Self {
        self.extensions = extensions;
        self
    }

    const fn file_names(mut self, file_names: &'static [&'static str]) -> Self {
        self.file_names = file_names;
        self
    }

    const fn injections(mut self, injections: &'static str) -> Self {
        self.injections = injections;
        self
    }

    /// The language of a file, by its name or extension.
    pub fn for_path(path: &(impl AsRef<OsStr> + ?Sized)) -> Option<&'static Self> {
        // Only its name counts.
        let path = Path::new(path);
        let name = path.file_name()?.to_str()?;
        if let Some(language) = LANGUAGES.iter().find(|language| language.file_names.contains(&name)) {
            return Some(language);
        }
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        LANGUAGES.iter().find(|language| language.extensions.contains(&extension.as_str()))
    }

    /// The language an embedding text names, by its name or a file extension
    /// (`QuickDocHighlightingHelper.guessLanguage`).
    pub fn named(name: &str) -> Option<&'static Self> {
        let name = name.to_ascii_lowercase();
        let named = LANGUAGES.iter().find(|language| language.name == name || language.aliases.contains(&name.as_str()));
        named.or_else(|| LANGUAGES.iter().find(|language| language.extensions.contains(&name.as_str())))
    }

    /// Whether the rules are compiled, which can take longer than a frame.
    pub(crate) fn is_ready(&self) -> bool {
        self.config.get().is_some()
    }

    /// Compiles the rules, unless they are already.
    pub fn prepare(&'static self) {
        self.config();
    }

    /// The compiled rules, made the first time they are needed.
    pub(crate) fn config(&'static self) -> Option<&'static Config> {
        self.config.get_or_init(|| self.compile().inspect_err(|error| log::error!("{} rules: {error}", self.name)).ok()).as_ref()
    }

    fn compile(&self) -> Result<Config, Box<dyn std::error::Error>> {
        let language = tree_sitter::Language::new(self.grammar);
        // Checks that the engine can run the grammar.
        tree_sitter::Parser::new().set_language(&language)?;
        let common = if self.is_markup() || self.name.starts_with("markdown") { String::new() } else { common_rules(&language) };
        let rules = [self.highlights, &[&common], self.ours].concat().join("\n");
        let highlights = Query::new(&language, &rules)?;
        let keys = highlights.capture_names().iter().map(|name| CaptureKeys::of(self.name, name)).collect();
        let injections = (!self.injections.is_empty()).then(|| Query::new(&language, self.injections)).transpose()?;
        Ok(Config { language, highlights, keys, injections })
    }
}

/// The rules for what looks the same in every language: its signs, and comments that aren't of a line.
fn common_rules(language: &tree_sitter::Language) -> String {
    let mut rules = String::new();
    for (sign, capture) in SIGNS.iter().filter(|(sign, _)| language.id_for_node_kind(sign, false) != 0) {
        rules += &format!("\"{sign}\" @{capture}\n");
    }
    if language.id_for_node_kind("comment", true) != 0 {
        rules += r#"((comment) @comment.block (#match? @comment.block "^/\\*"))"#;
        rules += "\n";
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_compiles() {
        for language in &LANGUAGES {
            if let Err(error) = language.compile() {
                panic!("{}: {error}", language.name);
            }
        }
    }

    #[test]
    fn languages_of_files() {
        let name = |path: &str| Language::for_path(Path::new(path)).map(|language| language.name);
        assert_eq!(name("src/main.rs"), Some("rust"));
        assert_eq!(name("Cargo.lock"), Some("toml"));
        assert_eq!(name("README.MD"), Some("markdown"));
        assert_eq!(name("notes.txt"), None);
        assert_eq!(name("rs"), None);
    }
}
