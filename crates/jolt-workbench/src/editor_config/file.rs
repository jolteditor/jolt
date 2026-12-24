//! `.editorconfig` files as texts, after the EditorConfig specification (<https://spec.editorconfig.org>).

use super::glob::Glob;

/// One `.editorconfig` file.
#[derive(Debug, Default)]
pub(super) struct ConfigFile {
    /// Files in folders above don't count.
    pub is_root: bool,
    sections: Vec<Section>,
}

#[derive(Debug)]
struct Section {
    /// None for a pattern that can't be for any file.
    glob: Option<Glob>,
    properties: Vec<(String, String)>,
}

impl ConfigFile {
    /// None with a line that is nothing it can be, as in IntelliJ (`EditorConfigLoadErrorHandler`).
    pub fn parse(text: &str) -> Option<Self> {
        let mut file = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            let line = without_comment(line);
            if let Some(header) = line.strip_prefix('[') {
                let glob = Glob::new(header.strip_suffix(']')?);
                file.sections.push(Section { glob, properties: Vec::new() });
                continue;
            }
            let (name, value) = line.split_once(['=', ':'])?;
            let (name, value) = (name.trim_end().to_lowercase(), value.trim_start());
            match file.sections.last_mut() {
                Some(section) => section.properties.push((name, value.to_owned())),
                None => file.is_root |= name == "root" && value.eq_ignore_ascii_case("true"),
            }
        }
        Some(file)
    }

    /// The properties for the file at `path`, relative to this one's folder, the ones that count last.
    pub fn properties<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a (String, String)> {
        let sections = self.sections.iter().filter(move |section| section.glob.as_ref().is_some_and(|glob| glob.matches(path)));
        sections.flat_map(|section| &section.properties)
    }
}

/// Without a comment after what the line has.
fn without_comment(line: &str) -> &str {
    let mut before = ' ';
    for (at, ch) in line.char_indices() {
        if matches!(ch, '#' | ';') && before.is_whitespace() {
            return line[..at].trim_end();
        }
        before = ch;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, path: &str) -> Option<String> {
        let file = ConfigFile::parse(text)?;
        Some(file.properties(path).map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn sections_and_properties() {
        let text = "\u{feff}; first\nROOT = True\nx=1\n\n[*]\r\n Indent_Style = Tab\r\n\tend_of_line:lf\n[*.rs]\nindent_style=space # not tabs\nkey = a=b;c\n[Makefile]\nz =\n";
        assert!(ConfigFile::parse(text).unwrap().is_root);
        assert_eq!(found(text, "a.rs").unwrap(), "indent_style=Tab end_of_line=lf indent_style=space key=a=b;c");
        assert_eq!(found(text, "x/Makefile").unwrap(), "indent_style=Tab end_of_line=lf z=");
        // Only before the first section.
        assert!(!ConfigFile::parse("[*]\nroot = true\n").unwrap().is_root);
    }

    #[test]
    fn brackets_and_comments_after_sections() {
        assert_eq!(found("[[ab].c] ; both\na=1\n", "a.c").unwrap(), "a=1");
        assert_eq!(found("[a#b;c]\na=1\n", "a#b;c").unwrap(), "a=1");
    }

    #[test]
    fn broken_files_do_not_count() {
        assert!(ConfigFile::parse("[*]\nindent_size=2\nfoo\n").is_none());
        assert!(ConfigFile::parse("[*\nindent_size=2\n").is_none());
        assert!(ConfigFile::parse("").is_some());
    }
}
