//! The Color Scheme pages (`com.intellij.application.options.colors`).

mod changes_preview;
mod description;
mod model;
mod options;
mod page;
mod preview;
mod root;
mod samples;
mod schemes;
mod value;

use crate::registry::UNTRANSLATED;
use model::SchemeOption;
use preview::{Customization, GENERAL_CUSTOMIZATION, SampleText};

pub use model::ColorSchemesModel;
pub use page::{ColorSchemePage, GENERAL_COLORS, GoToOption, search_hits};
pub use root::{ColorSchemesPage, search_hits as root_search_hits};
pub use schemes::ColorSchemesPanel;

/// The page with all of them (`ColorAndFontOptions.ID`).
pub const ID: &str = "reference.settingsdialog.IDE.editor.colors";

/// A page with colors (`ColorSettingsPage`, `ColorAndFontPanelFactory`).
pub struct ColorPage {
    /// The root page's id and the class of the page (`getPageConfigurableId`).
    pub id: &'static str,
    /// Where it goes among the others, the highest first (`DisplayPriority`); those with the same go by name.
    pub weight: i32,
    /// Its name's message, or [`UNTRANSLATED`] and a language's name.
    pub bundle: &'static str,
    pub key: &'static str,
    options: &'static [SchemeOption],
    preview: PagePreview,
}

/// What a page shows its colors with (`PreviewPanel`).
enum PagePreview {
    /// A text in its language (`SimpleEditorPreview`).
    Text(SampleText, Customization),
    /// Changed and annotated lines (`VcsPreviewPanel`).
    Changes,
}

/// `DisplayPriority`: the settings that aren't a language's, those that several have, and each language's.
const GENERAL_SETTINGS: i32 = 3;
const COMMON_SETTINGS: i32 = 2;
const LANGUAGE_SETTINGS: i32 = 1;

const PLAIN: Customization = Customization { folded: None, soft_margins: &[] };

/// The pages for what Jolt has colors for.
pub const PAGES: [ColorPage; 11] = [
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.GeneralColorsPage",
        weight: GENERAL_SETTINGS,
        bundle: "messages.OptionsBundle",
        key: "options.general.display.name",
        options: options::GENERAL,
        preview: PagePreview::Text(samples::GENERAL, GENERAL_CUSTOMIZATION),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.DefaultLanguageColorsPage",
        weight: GENERAL_SETTINGS,
        bundle: "messages.OptionsBundle",
        key: "options.language.defaults.display.name",
        options: options::LANGUAGE_DEFAULTS,
        preview: PagePreview::Text(samples::LANGUAGE_DEFAULTS, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.vcs.actions.VcsColorsPageFactory",
        weight: COMMON_SETTINGS,
        bundle: "messages.ApplicationBundle",
        key: "title.vcs",
        options: options::VCS,
        preview: PagePreview::Changes,
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.HTMLColorsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.XmlCoreBundle",
        key: "options.html.display.name",
        options: options::HTML,
        preview: PagePreview::Text(samples::HTML, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.json.highlighting.JsonColorsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.JsonBundle",
        key: "settings.display.name.json",
        options: options::JSON,
        preview: PagePreview::Text(samples::JSON, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.org.intellij.plugins.markdown.highlighting.MarkdownColorSettingsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.MarkdownBundle",
        key: "markdown.plugin.name",
        options: options::MARKDOWN,
        preview: PagePreview::Text(samples::MARKDOWN, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.jetbrains.python.highlighting.PythonColorsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.PySyntaxBundle",
        key: "python.colors.python",
        options: options::PYTHON,
        preview: PagePreview::Text(samples::PYTHON, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.sh.highlighter.ShColorPage",
        weight: LANGUAGE_SETTINGS,
        bundle: UNTRANSLATED,
        key: "Shell Script",
        options: options::SHELL,
        preview: PagePreview::Text(samples::SHELL, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.org.toml.ide.colors.TomlColorSettingsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: UNTRANSLATED,
        key: "TOML",
        options: options::TOML,
        preview: PagePreview::Text(samples::TOML, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.XMLColorsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.XmlCoreBundle",
        key: "options.xml.display.name",
        options: options::XML,
        preview: PagePreview::Text(samples::XML, PLAIN),
    },
    ColorPage {
        id: "reference.settingsdialog.IDE.editor.colors.org.jetbrains.yaml.YAMLColorsPage",
        weight: LANGUAGE_SETTINGS,
        bundle: "messages.YAMLBundle",
        key: "color.settings.yaml.name",
        options: options::YAML,
        preview: PagePreview::Text(samples::YAML, PLAIN),
    },
];
