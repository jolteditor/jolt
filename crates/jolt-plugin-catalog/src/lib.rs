//! Static registration is available to the action system without linking Wasmtime.
pub struct Plugin {
    pub id: &'static str,
    pub name: &'static str,
    pub languages: &'static [&'static str],
    pub worker: Option<&'static str>,
    pub ui: Option<&'static str>,
    pub actions: Option<&'static str>,
    pub selection_toolbar: Option<&'static str>,
}

include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// A language has at most one replacement for the standard code toolbar.
pub fn selection_toolbar(language: &str) -> Option<(&'static str, &'static str)> {
    PLUGINS.iter().filter(|p| p.languages.contains(&language)).find_map(|p| Some((p.id, p.selection_toolbar?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_declared_languages_replace_the_code_toolbar() {
        assert_eq!(selection_toolbar("markdown"), Some(("markdown", "Markdown.Toolbar.Floating")));
        assert_eq!(selection_toolbar("rust"), None);
        assert_eq!(selection_toolbar("unknown"), None);
    }
}
