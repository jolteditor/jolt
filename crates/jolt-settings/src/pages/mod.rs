//! The settings pages Jolt has ported, by their configurable ids.

mod actions_on_save;
mod appearance;
mod code_editing;
mod completion;
mod default_exclusions;
mod editor_appearance;
mod editor_general;
mod tabs;
pub use tabs::{TabOptions, TabsPage};
mod folding;
mod font;
mod general;
mod git;
mod inlay_hints;
pub mod keymap;
mod live_templates;
mod postfix_templates;
mod smart_keys;
mod tool_window_preview;
mod web_smart_keys;

use gpui::{AnyView, App, AppContext as _, Context, Entity};

use crate::SettingsDialog;

pub use actions_on_save::ActionsOnSavePage;
pub use appearance::{AppearanceOptions, AppearancePage, NavBarLocation};
pub use code_editing::CodeEditingPage;
pub use completion::{CompletionPage, CompletionPopupPage};
pub use default_exclusions::{DefaultExclusionsPage, ID as DEFAULT_EXCLUSIONS};
pub use editor_appearance::{EditorAppearanceOptions, EditorAppearancePage, set_shows_intention_preview, shows_intention_preview};
pub use editor_general::EditorGeneralPage;
pub use folding::CodeFoldingPage;
pub use font::FontPage;
pub use general::{GeneralOptions, GeneralPage};
pub use git::{GitOptions, GitPage};
pub use inlay_hints::InlayHintsPage;
pub use live_templates::{ID as LIVE_TEMPLATES, LiveTemplatesPage, edit_live_template};
pub use postfix_templates::{PostfixTemplatesPage, edit_postfix_template};
pub use smart_keys::SmartKeysPage;
pub use web_smart_keys::WebSmartKeysPage;

/// A page of the dialog (`Configurable`): created when first shown and kept until the dialog
/// closes, so its edits survive switching pages.
pub enum Page {
    Keymap(Entity<keymap::KeymapPage>),
    Appearance(Entity<AppearancePage>),
    Tabs(Entity<TabsPage>),
    EditorAppearance(Entity<EditorAppearancePage>),
    Font(Entity<FontPage>),
    Git(Entity<GitPage>),
    Completion(Entity<CompletionPage>),
    CompletionPopup(Entity<CompletionPopupPage>),
    SmartKeys(Entity<SmartKeysPage>),
    WebSmartKeys(Entity<WebSmartKeysPage>),
    CodeFolding(Entity<CodeFoldingPage>),
    EditorGeneral(Entity<EditorGeneralPage>),
    CodeEditing(Entity<CodeEditingPage>),
    General(Entity<GeneralPage>),
    DefaultExclusions(Entity<DefaultExclusionsPage>),
    InlayHints(Entity<InlayHintsPage>),
    LiveTemplates(Entity<LiveTemplatesPage>),
    PostfixTemplates(Entity<PostfixTemplatesPage>),
    ActionsOnSave(Entity<ActionsOnSavePage>),
}

/// A page's margin: none, `(11, 16, 16, 16)`, or `(5, 16, 10, 16)` for a UI DSL page
/// (`ConfigurableCardPanel`).
pub enum Margin {
    None,
    Panel,
    Dsl,
}

/// A page's texts for the settings search.
type SearchHits = fn(&mut App) -> Vec<gpui::SharedString>;

/// The settings search's index of the pages Jolt has ported (`SearchableOptionsRegistrarImpl`).
pub fn search_index(cx: &mut App) -> crate::search::SearchIndex {
    let mut index = crate::search::SearchIndex::default();
    let pages: [(&'static str, SearchHits); 18] = [
        ("preferences.lookFeel", appearance::search_hits),
        ("editor.preferences.tabs", tabs::search_hits),
        ("editor.preferences.appearance", editor_appearance::search_hits),
        ("editor.preferences.fonts.default", font::search_hits),
        ("vcs.Git", git::search_hits),
        (completion::ID, completion::search_hits),
        (completion::POPUP_ID, completion::popup_search_hits),
        (general::ID, general::search_hits),
        (smart_keys::ID, smart_keys::search_hits),
        (web_smart_keys::ID, web_smart_keys::search_hits),
        (folding::ID, folding::search_hits),
        (editor_general::ID, editor_general::search_hits),
        (code_editing::ID, code_editing::search_hits),
        (default_exclusions::ID, default_exclusions::search_hits),
        (inlay_hints::ID, inlay_hints::search_hits),
        (live_templates::ID, live_templates::search_hits),
        (postfix_templates::ID, postfix_templates::search_hits),
        (actions_on_save::ID, actions_on_save::search_hits),
    ];
    for (id, hits) in pages {
        for hit in hits(cx) {
            index.add(id, &hit);
        }
    }
    index
}

/// Whether Jolt has ported the page of a configurable id (`Page::create` has it).
pub fn is_ported(id: &str) -> bool {
    matches!(
        id,
        "preferences.keymap"
            | "preferences.lookFeel"
            | "editor.preferences.tabs"
            | "editor.preferences.appearance"
            | "editor.preferences.fonts.default"
            | "vcs.Git"
            | completion::ID
            | completion::POPUP_ID
            | smart_keys::ID
            | web_smart_keys::ID
            | folding::ID
            | editor_general::ID
            | code_editing::ID
            | general::ID
            | default_exclusions::ID
            | inlay_hints::ID
            | live_templates::ID
            | postfix_templates::ID
            | actions_on_save::ID
    )
}

impl Page {
    /// The page for a configurable id, if Jolt has ported it.
    pub fn create(id: &str, cx: &mut App) -> Option<Self> {
        match id {
            "preferences.keymap" => Some(Self::Keymap(cx.new(keymap::KeymapPage::new))),
            "preferences.lookFeel" => Some(Self::Appearance(cx.new(AppearancePage::new))),
            "editor.preferences.tabs" => Some(Self::Tabs(cx.new(TabsPage::new))),
            "editor.preferences.appearance" => Some(Self::EditorAppearance(cx.new(EditorAppearancePage::new))),
            "editor.preferences.fonts.default" => Some(Self::Font(cx.new(FontPage::new))),
            general::ID => Some(Self::General(cx.new(GeneralPage::new))),
            completion::ID => Some(Self::Completion(cx.new(|_| CompletionPage))),
            completion::POPUP_ID => Some(Self::CompletionPopup(cx.new(CompletionPopupPage::new))),
            smart_keys::ID => Some(Self::SmartKeys(cx.new(SmartKeysPage::new))),
            web_smart_keys::ID => Some(Self::WebSmartKeys(cx.new(WebSmartKeysPage::new))),
            folding::ID => Some(Self::CodeFolding(cx.new(CodeFoldingPage::new))),
            editor_general::ID => Some(Self::EditorGeneral(cx.new(EditorGeneralPage::new))),
            code_editing::ID => Some(Self::CodeEditing(cx.new(CodeEditingPage::new))),
            "vcs.Git" => Some(Self::Git(cx.new(GitPage::new))),
            default_exclusions::ID => Some(Self::DefaultExclusions(cx.new(DefaultExclusionsPage::new))),
            inlay_hints::ID => Some(Self::InlayHints(cx.new(InlayHintsPage::new))),
            live_templates::ID => Some(Self::LiveTemplates(cx.new(LiveTemplatesPage::new))),
            postfix_templates::ID => Some(Self::PostfixTemplates(cx.new(PostfixTemplatesPage::new))),
            actions_on_save::ID => Some(Self::ActionsOnSave(cx.new(ActionsOnSavePage::new))),
            _ => None,
        }
    }

    /// Whether the page fills the dialog and scrolls its own content (`Configurable.NoScroll`).
    pub fn scrolls_itself(&self) -> bool {
        matches!(
            self,
            Self::Keymap(_)
                | Self::Font(_)
                | Self::DefaultExclusions(_)
                | Self::InlayHints(_)
                | Self::LiveTemplates(_)
                | Self::PostfixTemplates(_)
                | Self::ActionsOnSave(_)
        )
    }

    /// Re-renders the dialog when the page changes, for its Apply button.
    pub fn observe(&self, cx: &mut Context<SettingsDialog>) {
        match self {
            Self::Appearance(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::Tabs(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::EditorAppearance(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::CompletionPopup(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::SmartKeys(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::WebSmartKeys(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::CodeFolding(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::EditorGeneral(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::CodeEditing(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::Completion(page) => cx.subscribe(page, |dialog, _, event: &completion::GoToPage, cx| dialog.select(event.0, cx)).detach(),
            Self::General(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::Keymap(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::Font(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::Git(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::DefaultExclusions(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::InlayHints(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::PostfixTemplates(page) => cx.observe(page, |_, _, cx| cx.notify()).detach(),
            Self::ActionsOnSave(page) => {
                cx.observe(page, |_, _, cx| cx.notify()).detach();
                cx.subscribe(page, |dialog, _, event: &completion::GoToPage, cx| dialog.select(event.0, cx)).detach();
            }
            Self::LiveTemplates(page) => {
                cx.observe(page, |dialog, _, cx| dialog.page_changed(cx)).detach();
                cx.subscribe(page, |dialog, _, _: &live_templates::EditShortcut, cx| {
                    dialog.select_action(live_templates::SHORTCUT_ACTION, cx)
                })
                .detach();
            }
        }
    }

    pub fn view(&self) -> AnyView {
        match self {
            Self::Appearance(page) => page.clone().into(),
            Self::Tabs(page) => page.clone().into(),
            Self::EditorAppearance(page) => page.clone().into(),
            Self::CompletionPopup(page) => page.clone().into(),
            Self::SmartKeys(page) => page.clone().into(),
            Self::WebSmartKeys(page) => page.clone().into(),
            Self::CodeFolding(page) => page.clone().into(),
            Self::EditorGeneral(page) => page.clone().into(),
            Self::CodeEditing(page) => page.clone().into(),
            Self::Completion(page) => page.clone().into(),
            Self::General(page) => page.clone().into(),
            Self::Keymap(page) => page.clone().into(),
            Self::Font(page) => page.clone().into(),
            Self::Git(page) => page.clone().into(),
            Self::DefaultExclusions(page) => page.clone().into(),
            Self::InlayHints(page) => page.clone().into(),
            Self::LiveTemplates(page) => page.clone().into(),
            Self::PostfixTemplates(page) => page.clone().into(),
            Self::ActionsOnSave(page) => page.clone().into(),
        }
    }

    /// Tells the page how wide it is shown.
    pub fn set_width(&self, width: f32, cx: &mut App) {
        match self {
            Self::Appearance(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::Tabs(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::EditorAppearance(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::CompletionPopup(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::SmartKeys(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::WebSmartKeys(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::CodeFolding(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::EditorGeneral(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::CodeEditing(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::Completion(_) => {}
            Self::General(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::Git(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::Keymap(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::InlayHints(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::LiveTemplates(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::PostfixTemplates(page) => page.update(cx, |page, _| page.set_width(width)),
            Self::Font(_) | Self::DefaultExclusions(_) | Self::ActionsOnSave(_) => {}
        }
    }

    /// The width the page's rows need (its panel's preferred width): the page scrolls sideways
    /// when it is shown narrower. The Git page's rows fill the width they are given, and the Font
    /// page doesn't scroll (`Configurable.NoScroll`).
    pub fn preferred_width(&self, cx: &App) -> f32 {
        match self {
            Self::Appearance(page) => page.read(cx).preferred_width(),
            Self::Tabs(page) => page.read(cx).preferred_width(),
            Self::EditorAppearance(page) => page.read(cx).preferred_width(),
            Self::CompletionPopup(page) => page.read(cx).preferred_width(),
            Self::SmartKeys(page) => page.read(cx).preferred_width(),
            Self::WebSmartKeys(page) => page.read(cx).preferred_width(),
            Self::CodeFolding(page) => page.read(cx).preferred_width(),
            Self::EditorGeneral(page) => page.read(cx).preferred_width(),
            Self::CodeEditing(page) => page.read(cx).preferred_width(),
            Self::Completion(_) => 0.,
            Self::General(page) => page.read(cx).preferred_width(),
            Self::Keymap(_)
            | Self::Git(_)
            | Self::Font(_)
            | Self::DefaultExclusions(_)
            | Self::InlayHints(_)
            | Self::LiveTemplates(_)
            | Self::PostfixTemplates(_)
            | Self::ActionsOnSave(_) => 0.,
        }
    }

    pub fn margin(&self) -> Margin {
        match self {
            Self::Tabs(_) => Margin::Dsl,
            Self::Completion(_)
            | Self::CompletionPopup(_)
            | Self::SmartKeys(_)
            | Self::WebSmartKeys(_)
            | Self::CodeFolding(_)
            | Self::EditorGeneral(_)
            | Self::CodeEditing(_)
            | Self::Appearance(_)
            | Self::EditorAppearance(_)
            | Self::General(_)
            | Self::Git(_)
            | Self::DefaultExclusions(_) => Margin::Dsl,
            Self::InlayHints(_) | Self::LiveTemplates(_) | Self::PostfixTemplates(_) | Self::ActionsOnSave(_) => Margin::Panel,
            // `Configurable.NoMargin` and `NoScroll`.
            Self::Font(_) | Self::Keymap(_) => Margin::None,
        }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        match self {
            Self::Appearance(page) => page.read(cx).is_modified(cx),
            Self::Tabs(page) => page.read(cx).is_modified(cx),
            Self::EditorAppearance(page) => page.read(cx).is_modified(cx),
            Self::CompletionPopup(page) => page.read(cx).is_modified(cx),
            Self::SmartKeys(page) => page.read(cx).is_modified(cx),
            Self::WebSmartKeys(page) => page.read(cx).is_modified(cx),
            Self::CodeFolding(page) => page.read(cx).is_modified(cx),
            Self::EditorGeneral(page) => page.read(cx).is_modified(cx),
            Self::CodeEditing(page) => page.read(cx).is_modified(cx),
            Self::Completion(_) => false,
            Self::General(page) => page.read(cx).is_modified(cx),
            Self::Keymap(page) => page.read(cx).is_modified(cx),
            Self::Font(page) => page.read(cx).is_modified(cx),
            Self::Git(page) => page.read(cx).is_modified(cx),
            Self::DefaultExclusions(page) => page.read(cx).is_modified(cx),
            Self::InlayHints(page) => page.read(cx).is_modified(cx),
            Self::LiveTemplates(page) => page.read(cx).is_modified(cx),
            Self::PostfixTemplates(page) => page.read(cx).is_modified(cx),
            Self::ActionsOnSave(page) => page.read(cx).is_modified(),
        }
    }

    /// Applies the page's changes, or tells why it can't (`ConfigurationException`).
    pub fn apply(&self, cx: &mut App) -> Result<(), gpui::SharedString> {
        match self {
            Self::Appearance(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::Tabs(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::EditorAppearance(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::CompletionPopup(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::SmartKeys(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::WebSmartKeys(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::CodeFolding(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::EditorGeneral(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::CodeEditing(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::Completion(_) => {}
            Self::General(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::Keymap(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::Font(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::Git(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::DefaultExclusions(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::InlayHints(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::LiveTemplates(page) => return page.update(cx, |page, cx| page.apply(cx)),
            Self::PostfixTemplates(page) => page.update(cx, |page, cx| page.apply(cx)),
            Self::ActionsOnSave(page) => page.update(cx, |page, cx| page.apply(cx)),
        }
        Ok(())
    }

    pub fn reset(&self, cx: &mut App) {
        match self {
            Self::Appearance(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::Tabs(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::EditorAppearance(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::CompletionPopup(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::SmartKeys(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::WebSmartKeys(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::CodeFolding(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::EditorGeneral(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::CodeEditing(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::Completion(_) => {}
            Self::General(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::Keymap(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::Font(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::Git(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::DefaultExclusions(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::InlayHints(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::LiveTemplates(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::PostfixTemplates(page) => page.update(cx, |page, cx| page.reset(cx)),
            Self::ActionsOnSave(page) => page.update(cx, |page, cx| page.reset(cx)),
        }
    }
}
