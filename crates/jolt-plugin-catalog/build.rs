use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    api: String,
    parts: Parts,
    #[serde(default)]
    contributes: Contributions,
    #[serde(default)]
    languages: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    worker: Option<String>,
    ui: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Contributions {
    actions: Option<String>,
    selection_toolbar: Option<String>,
}

fn main() {
    let plugins_dir = Path::new("../../plugins").canonicalize().unwrap();
    println!("cargo::rerun-if-changed={}", plugins_dir.display());
    let mut catalog = String::from("pub static PLUGINS:&[Plugin]=&[\n");
    let mut owners = BTreeMap::new();
    let mut names: Vec<String> = fs::read_dir(&plugins_dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    names.sort();

    let mut markdown = false;
    for name in names {
        let path = plugins_dir.join(&name).join("plugin.toml");
        let manifest: Manifest = toml::from_str(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(manifest.id, name, "plugin ID must match its directory");
        assert_eq!(manifest.api, "0.1", "unsupported plugin API for {name}");
        assert!(!manifest.name.trim().is_empty(), "{name} needs a display name");
        let parts = manifest.parts;
        assert!(parts.worker.is_some() || parts.ui.is_some(), "{name} has no components");
        if parts.ui.is_some() {
            assert!(!manifest.languages.is_empty(), "{name} must declare which languages activate its UI");
            markdown |= name == "markdown" && manifest.languages.iter().any(|id| id == "markdown");
        }

        let Contributions { actions, selection_toolbar } = manifest.contributes;
        let mut descriptor = String::from("None");
        if let Some(file) = actions {
            assert!(parts.ui.is_some(), "{name} needs a UI component for actions");
            assert!(file.ends_with(".xml") && Path::new(&file).file_name() == Some(file.as_ref()), "invalid action descriptor for {name}");
            let path = plugins_dir.join(&name).join(file);
            let xml = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let doc = roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if let Some(group) = &selection_toolbar {
                assert!(
                    !group.trim().is_empty()
                        && doc.descendants().any(|n| n.has_tag_name("group") && n.attribute("id") == Some(group.as_str())),
                    "{name} has no toolbar group {group}"
                );
                for language in &manifest.languages {
                    if let Some(other) = owners.insert(language.clone(), name.clone()) {
                        panic!("{other} and {name} both register a selection toolbar for {language}");
                    }
                }
            }
            descriptor = format!("Some(include_str!({path:?}))");
        } else {
            assert!(selection_toolbar.is_none(), "{name} must declare actions for its toolbar");
        }
        writeln!(catalog,"Plugin{{ id:{name:?}, name:{:?}, languages:&{:?}, worker:{:?}, ui:{:?}, actions:{descriptor}, selection_toolbar:{selection_toolbar:?} }},",manifest.name,manifest.languages,parts.worker,parts.ui).unwrap();
    }
    assert!(markdown, "Jolt requires the Markdown UI component");
    assert_eq!(owners.get("markdown").map(String::as_str), Some("markdown"), "Markdown must provide its selection toolbar");
    catalog.push_str("];\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("catalog.rs"), catalog).unwrap();
}
