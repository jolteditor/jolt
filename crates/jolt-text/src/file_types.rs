// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/LanguageRef.kt (FileTypeRef)
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/FileTypeComparator.java
// - platform/platform-impl/src/com/intellij/openapi/fileTypes/impl/FileTypeManagerImpl.java (a file's type)

//! The file types Jolt knows (`FileTypeManager`), by the names of their files. The names are IntelliJ's for the types its plugins
//! register; the languages it leaves to TextMate bundles are types of their own here.

/// `FileType`.
use jolt_util::machine_path::MachinePath;

#[derive(Debug, PartialEq, Eq)]
pub struct FileType {
    /// `getName`, which settings store.
    pub name: &'static str,
    /// `getDisplayName`.
    pub display_name: &'static str,
    binary: bool,
    /// The files' extensions and whole names, in lowercase.
    extensions: &'static [&'static str],
    file_names: &'static [&'static str],
}

/// The types of files that name others to ignore, whose language has no names.
const IGNORE_FILES: [&str; 3] = ["AnalysisIgnore", "GitIgnore file", "IgnoreLang file"];

const fn text(name: &'static str, extensions: &'static [&'static str]) -> FileType {
    FileType { name, display_name: name, binary: false, extensions, file_names: &[] }
}

impl FileType {
    /// `isBinary`.
    pub fn is_binary(&self) -> bool {
        self.binary
    }

    /// A name for each pattern of its files.
    pub fn sample_names(&self) -> impl Iterator<Item = String> {
        let named = self.extensions.iter().map(|extension| format!("a.{extension}"));
        named.chain(self.file_names.iter().map(|name| (*name).to_owned()))
    }

    /// Whether it is a language's, which can have names.
    pub fn is_language(&self) -> bool {
        !self.binary && !IGNORE_FILES.contains(&self.name) && ![&DIRECTORY, &PLAIN_TEXT].contains(&self) && self.name != "SVG"
    }

    /// The name of its language (`Language.getDisplayName`), which some types show otherwise.
    pub fn language_name(&self) -> &'static str {
        match self.name {
            "EditorConfig" | "SVG" => self.name,
            _ => self.display_name,
        }
    }

    /// `getDefaultExtension`: the extension of a new file.
    pub fn default_extension(&self) -> Option<&'static str> {
        self.extensions.first().copied()
    }

    const fn shown_as(mut self, display_name: &'static str) -> Self {
        self.display_name = display_name;
        self
    }

    const fn file_names(mut self, file_names: &'static [&'static str]) -> Self {
        self.file_names = file_names;
        self
    }

    const fn binary(mut self) -> Self {
        self.binary = true;
        self
    }
}

/// `GotoFileModel.DIRECTORY_FILE_TYPE_REF`: what the search for files takes folders for.
pub static DIRECTORY: FileType = text("Directory", &[]);
/// `PlainTextFileType`, also the type of a file of no other whose content is text.
pub static PLAIN_TEXT: FileType = text("PLAIN_TEXT", &["txt", "lock"]).shown_as("Plain text");
/// `UnknownFileType`.
pub static UNKNOWN: FileType = text("UNKNOWN", &[]).shown_as("Unknown").binary();

pub static TYPES: [FileType; 28] = [
    text("AnalysisIgnore", &["analysisignore"]),
    text("C", &["c"]),
    text("C#", &["cs"]),
    text("C++", &["cpp", "cc", "cxx", "c++", "h", "hpp", "hh", "hxx", "h++", "inl", "ipp", "tpp", "cppm", "ixx"]),
    text("CSS", &["css"]),
    text("EditorConfig", &["editorconfig"]).shown_as("File containing settings for editor"),
    text("GitIgnore file", &["gitignore"]).shown_as(".gitignore (GitIgnore)"),
    text("Go", &["go"]),
    text("HTML", &["html", "htm", "xhtml"]),
    text("IgnoreLang file", &["ignore"]).shown_as(".ignore (IgnoreLang)").file_names(&[".dockerignore"]),
    text("JAVA", &["java"]).shown_as("Java"),
    text("JavaScript", &["js", "mjs", "cjs", "jsx"]),
    text("JSON", &["json", "jsonc", "webmanifest"]).file_names(&[".prettierrc", ".eslintrc", ".babelrc"]),
    text("Markdown", &["md", "markdown"]),
    text("PHP", &["php", "phtml"]),
    text("Properties", &["properties"]),
    text("Python", &["py", "pyi", "pyw"]),
    text("Ruby", &["rb", "rake", "gemspec"]).file_names(&["gemfile", "rakefile", "podfile"]),
    text("Rust", &["rs"]),
    text("Shell Script", &["sh", "bash", "zsh"]).file_names(&[".bashrc", ".bash_profile", ".profile", ".zshrc", ".zprofile", ".zshenv"]),
    text("SVG", &["svg"]).shown_as("Scalable Vector Graphics"),
    text("TOML", &["toml"]).file_names(&["cargo.lock", "poetry.lock", "uv.lock"]),
    text("TypeScript", &["ts", "mts", "cts"]),
    text("TypeScript JSX", &["tsx"]),
    text("XML", jolt_syntax::XML_EXTENSIONS).file_names(&["web.config", "app.config", "nuget.config", "packages.config"]),
    text("YAML", &["yml", "yaml"]),
    text("ARCHIVE", &["zip", "jar", "gz", "tar"]).shown_as("Archive").binary(),
    text("Image", &["png", "jpg", "jpeg", "gif", "ico", "bmp", "webp"]).binary(),
];

/// `FileSearchEverywhereContributor.getAllFileTypes`: folders, then every type as
/// `FileTypeComparator` orders them: text before binary, by name, the unknown one last.
pub fn all() -> Vec<&'static FileType> {
    let mut types: Vec<_> = TYPES.iter().chain([&PLAIN_TEXT]).collect();
    types.sort_by_key(|file_type| (file_type.binary, file_type.name.to_lowercase()));
    types.insert(0, &DIRECTORY);
    types.push(&UNKNOWN);
    types
}

/// The type of files with this name.
pub fn of_name(name: &str) -> Option<&'static FileType> {
    let name = name.to_lowercase();
    if let Some(found) = TYPES.iter().find(|file_type| file_type.file_names.contains(&name.as_str())) {
        return Some(found);
    }
    match name.rsplit_once('.') {
        Some((_, extension)) => TYPES.iter().chain([&PLAIN_TEXT]).find(|file_type| file_type.extensions.contains(&extension)),
        // Files without an extension mostly are text.
        None => Some(&PLAIN_TEXT),
    }
}

/// Whether the name alone says that a file has a text.
pub fn is_known_text(path: &MachinePath) -> bool {
    let name = path.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    let has_type = TYPES.iter().any(|file_type| file_type.file_names.contains(&name.as_str())) || name.contains('.');
    has_type && of_name(&name).is_some_and(|file_type| !file_type.binary)
}

/// Whether a file's type is the one of properties files.
pub fn is_properties(path: &MachinePath) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("properties"))
}

/// `ProjectCoreUtil.isProjectOrWorkspaceFile`: whether a file or folder is a part of the project's
/// configuration, `.idea`, what is in it, and the files of an `InternalFileType` (modules,
/// projects and workspaces).
pub fn is_project_or_workspace_file(path: &MachinePath) -> bool {
    let internal = path.extension().is_some_and(|extension| ["iml", "ipr", "iws"].iter().any(|kind| extension.eq_ignore_ascii_case(kind)));
    internal || path.components().any(|part| part.as_os_str() == ".idea")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_then_text_then_binary() {
        let names: Vec<_> = all().iter().map(|file_type| file_type.display_name).collect();
        assert_eq!(names[..4], ["Directory", "AnalysisIgnore", "C", "C#"]);
        assert_eq!(names[names.len() - 4..], ["YAML", "Archive", "Image", "Unknown"]);
        let place = |name| names.iter().position(|shown| *shown == name);
        assert!(place("PHP") < place("Plain text") && place("Plain text") < place("Properties"));
    }

    #[test]
    fn types_of_names() {
        let name = |file: &str| of_name(file).map(|file_type| file_type.name);
        assert_eq!(name("main.rs"), Some("Rust"));
        assert_eq!(name("Cargo.lock"), Some("TOML"));
        assert_eq!(name("yarn.lock"), Some("PLAIN_TEXT"));
        assert_eq!(name("LICENSE"), Some("PLAIN_TEXT"));
        assert_eq!(name(".gitignore"), Some("GitIgnore file"));
        assert_eq!(name("logo.SVG"), Some("SVG"));
        assert_eq!(name("a.bin"), None);
    }

    /// The languages without highlighting.
    const PLAIN: [&str; 2] = ["EditorConfig", "Properties"];

    /// A language with highlighting has a file type.
    #[test]
    fn languages_have_types() {
        for file_type in TYPES.iter().filter(|file_type| file_type.is_language() && !PLAIN.contains(&file_type.name)) {
            for extension in file_type.extensions {
                let file = format!("a.{extension}");
                assert!(jolt_syntax::Language::for_path(MachinePath::new(&file)).is_some(), "{file}");
            }
        }
    }

    #[test]
    fn finds_project_files() {
        let is = |path: &str| is_project_or_workspace_file(MachinePath::new(path));
        assert!(is("/p/.idea") && is("/p/.idea/misc.xml") && is("/p/a/b.iml") && is("/p/a.IWS"));
        assert!(!is("/p/idea/misc.xml") && !is("/p/src/iml.rs") && !is("/p/.ideas/a.xml"));
    }
}
