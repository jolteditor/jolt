//! The settings pages Jolt has ported, by their configurable ids.

mod actions_on_save;
mod advanced;
mod appearance;
mod breadcrumbs;
mod code_editing;
pub mod color_scheme;
pub mod commit;
mod completion;
pub mod confirmation;
mod default_exclusions;
mod editor_appearance;
mod editor_general;
mod tabs;
pub use tabs::{NextTab, TabOptions, TabsPage};
mod diff;
mod file_encodings;
mod folding;
mod font;
mod general;
mod git;
mod inlay_hints;
pub mod keymap;
mod language_boxes;
mod language_smart_keys;
mod live_templates;
mod log;
mod postfix_templates;
mod presentation_assistant;
mod smart_keys;
mod sticky_lines;
mod tool_window_preview;
mod updates;

use gpui::{AnyView, App, AppContext as _, Context, Entity, EventEmitter, Render, SharedString, Window};

use crate::SettingsDialog;

pub use actions_on_save::ActionsOnSavePage;
pub use advanced::AdvancedSettingsPage;
pub use appearance::{AppearanceOptions, AppearancePage, MainMenuMode, NavBarLocation};
pub use breadcrumbs::{BreadcrumbsPage, shows_breadcrumbs_for};
pub use code_editing::CodeEditingPage;
pub use commit::CommitPage;
pub use completion::{CompletionPage, CompletionPopupPage, GoToPage};
pub use confirmation::ConfirmationPage;
pub use default_exclusions::{DefaultExclusionsPage, ID as DEFAULT_EXCLUSIONS};
pub use diff::{DiffPage, DiffSettings};
pub use editor_appearance::{EditorAppearanceOptions, EditorAppearancePage, set_shows_intention_preview, shows_intention_preview};
pub use editor_general::EditorGeneralPage;
pub use file_encodings::{FileEncodingsPage, FileIcons};
pub use folding::CodeFoldingPage;
pub use font::FontPage;
pub use general::{GeneralOptions, GeneralPage, ProcessClosing};
pub use git::{GitOptions, GitPage, GitSigning, ReadGitSigning};
pub use inlay_hints::InlayHintsPage;
pub use live_templates::{ID as LIVE_TEMPLATES, LiveTemplatesPage, edit_live_template, save_as_live_template};
pub use log::LogPage;
pub use postfix_templates::{PostfixTemplatesPage, edit_postfix_template};
pub use presentation_assistant::{ID as PRESENTATION_ASSISTANT, PresentationAssistantPage};
pub use smart_keys::SmartKeysPage;
pub use sticky_lines::{ID as STICKY_LINES, StickyLinesPage};
pub use updates::{ID as UPDATES, UpdateOptions, UpdateService, UpdatesPage};

/// A page's margin: none, `(11, 16, 16, 16)`, or `(5, 16, 10, 16)` for a UI DSL page
/// (`ConfigurableCardPanel`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Margin {
    None,
    Panel,
    Dsl,
}

/// A page of the dialog (`Configurable`): created when first shown and kept until the dialog
/// closes, so its edits survive switching pages.
pub trait SettingsPage: Render + Sized {
    const MARGIN: Margin;
    /// Whether it fills the dialog and scrolls its own content (`Configurable.NoScroll`).
    const SCROLLS_ITSELF: bool = false;

    /// Tells the page how wide it is shown.
    fn set_width(&mut self, _: f32) {}

    /// The width the page's rows need (its panel's preferred width): the page scrolls sideways when it is shown narrower. None
    /// for a page whose rows fill the width they are given.
    fn preferred_width(&self) -> f32 {
        0.
    }

    fn is_modified(&self, cx: &App) -> bool;

    /// The least width of a page that lays out by itself: the divider beside it goes no further.
    fn minimum_width(&self, _: &Window, _: &App) -> f32 {
        0.
    }

    /// Applies the page's changes, or tells why it can't (`ConfigurationException`).
    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString>;

    fn reset(&mut self, cx: &mut Context<Self>);

    /// Shows what the settings search found on the page (`SearchableConfigurable.enableSearch`).
    fn search(&mut self, _option: &str, _: &mut Context<Self>) {}

    /// Re-renders the dialog when the page changes, for its Apply button.
    fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
        cx.observe(page, |_, _, cx| cx.notify()).detach();
    }
}

/// A [`SettingsPage`] of any kind, as the dialog keeps it.
pub trait AnyPage {
    fn view(&self) -> AnyView;
    fn margin(&self) -> Margin;
    fn scrolls_itself(&self) -> bool;
    fn observe(&self, cx: &mut Context<SettingsDialog>);
    fn set_width(&self, width: f32, cx: &mut App);
    fn preferred_width(&self, cx: &App) -> f32;
    fn minimum_width(&self, window: &Window, cx: &App) -> f32;
    fn is_modified(&self, cx: &App) -> bool;
    fn apply(&self, cx: &mut App) -> Result<(), SharedString>;
    fn reset(&self, cx: &mut App);
    fn search(&self, option: &str, cx: &mut App);
}

impl<P: SettingsPage> AnyPage for Entity<P> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn margin(&self) -> Margin {
        P::MARGIN
    }

    fn scrolls_itself(&self) -> bool {
        P::SCROLLS_ITSELF
    }

    fn observe(&self, cx: &mut Context<SettingsDialog>) {
        P::observe(self, cx);
    }

    fn set_width(&self, width: f32, cx: &mut App) {
        self.update(cx, |page, _| SettingsPage::set_width(page, width));
    }

    fn preferred_width(&self, cx: &App) -> f32 {
        SettingsPage::preferred_width(self.read(cx))
    }

    fn is_modified(&self, cx: &App) -> bool {
        SettingsPage::is_modified(self.read(cx), cx)
    }

    fn apply(&self, cx: &mut App) -> Result<(), SharedString> {
        self.update(cx, |page, cx| SettingsPage::apply(page, cx))
    }

    fn reset(&self, cx: &mut App) {
        self.update(cx, |page, cx| SettingsPage::reset(page, cx));
    }

    fn search(&self, option: &str, cx: &mut App) {
        self.update(cx, |page, cx| SettingsPage::search(page, option, cx));
    }

    fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        SettingsPage::minimum_width(self.read(cx), window, cx)
    }
}

/// Goes to the pages that a page's links ask for.
fn follow_links<P: EventEmitter<GoToPage>>(page: &Entity<P>, cx: &mut Context<SettingsDialog>) {
    cx.subscribe(page, |dialog, _, event: &GoToPage, cx| dialog.select(event.0, cx)).detach();
}

/// Goes to the color scheme options that a page asks for.
fn follow_options<P: EventEmitter<color_scheme::GoToOption>>(page: &Entity<P>, cx: &mut Context<SettingsDialog>) {
    cx.subscribe(page, |dialog, _, event: &color_scheme::GoToOption, cx| {
        dialog.select(event.page, cx);
        if let Some(page) = dialog.page::<color_scheme::ColorSchemePage>(event.page) {
            page.update(cx, |page, cx| page.select_option(event.path, cx));
        }
    })
    .detach();
}

pub type Page = Box<dyn AnyPage>;

/// Makes a page of a type with the methods named in the braces; the others stay the trait's.
macro_rules! settings_page {
    ($page:ty, $margin:ident $(, scrolls_itself: $scrolls:literal)? { $($method:ident)* } $($links:ident)?) => {
        impl SettingsPage for $page {
            const MARGIN: Margin = Margin::$margin;
            $(const SCROLLS_ITSELF: bool = $scrolls;)?
            settings_page!(@values);
            $(settings_page!(@$method);)*
            $(settings_page!(@$links);)?
        }
    };
    (@values) => {
        fn is_modified(&self, cx: &App) -> bool {
            self.is_modified(cx)
        }

        fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString> {
            self.apply(cx);
            Ok(())
        }

        fn reset(&mut self, cx: &mut Context<Self>) {
            self.reset(cx);
        }
    };
    (@set_width) => {
        fn set_width(&mut self, width: f32) {
            self.set_width(width);
        }
    };
    // The page's links go to other pages (`GoToPage`).
    (@with_links) => {
        fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
            cx.observe(page, |_, _, cx| cx.notify()).detach();
            follow_links(page, cx);
        }
    };
    (@with_option_links) => {
        fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
            cx.observe(page, |_, _, cx| cx.notify()).detach();
            follow_links(page, cx);
            follow_options(page, cx);
        }
    };
    (@preferred_width) => {
        fn preferred_width(&self) -> f32 {
            self.preferred_width()
        }
    };
    (@show_found) => {
        fn search(&mut self, option: &str, cx: &mut Context<Self>) {
            self.show_found(option, cx);
        }
    };
    (@minimum_width) => {
        fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
            self.minimum_width(window, cx)
        }
    };
}

settings_page!(AppearancePage, Dsl { set_width preferred_width } with_links);
settings_page!(TabsPage, Dsl { set_width preferred_width });
settings_page!(EditorAppearancePage, Dsl { set_width preferred_width });
settings_page!(CompletionPopupPage, Dsl { set_width preferred_width });
settings_page!(SmartKeysPage, Dsl { set_width preferred_width });
settings_page!(language_smart_keys::LanguageSmartKeysPage, Dsl { set_width preferred_width });
settings_page!(StickyLinesPage, Dsl {} with_option_links);
settings_page!(BreadcrumbsPage, Dsl {} with_option_links);
settings_page!(CodeFoldingPage, Dsl { set_width preferred_width });
settings_page!(EditorGeneralPage, Dsl { set_width preferred_width });
settings_page!(CodeEditingPage, Dsl { set_width preferred_width });
settings_page!(GeneralPage, Dsl { set_width preferred_width });
settings_page!(DiffPage, Dsl { set_width preferred_width });
settings_page!(UpdatesPage, Dsl { set_width preferred_width });
settings_page!(GitPage, Dsl { set_width preferred_width });
settings_page!(CommitPage, Dsl { set_width preferred_width });
settings_page!(ConfirmationPage, Dsl { set_width preferred_width });
settings_page!(LogPage, Dsl { set_width preferred_width });
settings_page!(PresentationAssistantPage, Dsl { set_width preferred_width });
settings_page!(DefaultExclusionsPage, Dsl, scrolls_itself: true {});
settings_page!(AdvancedSettingsPage, Dsl, scrolls_itself: true { set_width show_found });
settings_page!(FileEncodingsPage, Dsl, scrolls_itself: true { minimum_width });
settings_page!(InlayHintsPage, Panel, scrolls_itself: true { set_width });
settings_page!(PostfixTemplatesPage, Panel, scrolls_itself: true { set_width });
// `Configurable.NoMargin` and `NoScroll`.
settings_page!(FontPage, None, scrolls_itself: true {} with_option_links);
settings_page!(keymap::KeymapPage, None, scrolls_itself: true { set_width minimum_width });
settings_page!(color_scheme::ColorSchemesPage, None, scrolls_itself: true { set_width } with_links);
settings_page!(ActionsOnSavePage, Panel, scrolls_itself: true {} with_links);

impl SettingsPage for color_scheme::ColorSchemePage {
    const MARGIN: Margin = Margin::Panel;
    const SCROLLS_ITSELF: bool = true;

    fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        self.minimum_width(window, cx)
    }

    fn is_modified(&self, cx: &App) -> bool {
        self.is_modified(cx)
    }

    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.apply(cx);
        Ok(())
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.reset(cx);
    }

    fn search(&mut self, option: &str, cx: &mut Context<Self>) {
        self.select_option(option, cx);
    }

    fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
        cx.observe(page, |_, _, cx| cx.notify()).detach();
        follow_links(page, cx);
        follow_options(page, cx);
    }
}

impl SettingsPage for CompletionPage {
    const MARGIN: Margin = Margin::Dsl;

    fn is_modified(&self, _: &App) -> bool {
        false
    }

    fn apply(&mut self, _: &mut Context<Self>) -> Result<(), SharedString> {
        Ok(())
    }

    fn reset(&mut self, _: &mut Context<Self>) {}

    fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
        follow_links(page, cx);
    }
}

impl SettingsPage for LiveTemplatesPage {
    const MARGIN: Margin = Margin::Panel;
    const SCROLLS_ITSELF: bool = true;

    fn set_width(&mut self, width: f32) {
        self.set_width(width);
    }

    fn is_modified(&self, cx: &App) -> bool {
        self.is_modified(cx)
    }

    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.apply(cx)
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.reset(cx);
    }

    fn observe(page: &Entity<Self>, cx: &mut Context<SettingsDialog>) {
        cx.observe(page, |dialog, _, cx| dialog.page_changed(cx)).detach();
        cx.subscribe(page, |dialog, _, _: &live_templates::EditShortcut, cx| dialog.select_action(live_templates::SHORTCUT_ACTION, cx))
            .detach();
    }
}

/// A page Jolt has ported.
struct PortedPage {
    /// Its configurable id.
    id: &'static str,
    create: fn(&mut App) -> Page,
    /// Its texts for the settings search.
    search_hits: Option<fn(&mut App) -> Vec<SharedString>>,
}

/// How to create a page: with its type's `new`.
fn create<P: SettingsPage>(new: impl FnOnce(&mut Context<P>) -> P, cx: &mut App) -> Page {
    Box::new(cx.new(new))
}

/// The pages Jolt has ported, but for those of the color scheme ([`color_scheme::PAGES`]).
const PORTED: [PortedPage; 33] = {
    use language_smart_keys::{JSON, LanguageSmartKeysPage, MARKDOWN, WEB, YAML};
    macro_rules! page {
        ($id:expr, $new:expr $(, $hits:expr)?) => {
            PortedPage { id: $id, create: |cx| create($new, cx), search_hits: page!(@ $($hits)?) }
        };
        (@) => {
            None
        };
        (@ $hits:expr) => {
            Some($hits)
        };
    }
    [
        page!("preferences.keymap", keymap::KeymapPage::new),
        page!("preferences.lookFeel", AppearancePage::new, appearance::search_hits),
        page!("editor.preferences.tabs", TabsPage::new, tabs::search_hits),
        page!("editor.preferences.appearance", EditorAppearancePage::new, editor_appearance::search_hits),
        page!(color_scheme::ID, color_scheme::ColorSchemesPage::new, color_scheme::root_search_hits),
        page!("editor.preferences.fonts.default", FontPage::new, font::search_hits),
        page!("vcs.Git", GitPage::new, git::search_hits),
        page!(commit::ID, CommitPage::new, commit::search_hits),
        page!(confirmation::ID, ConfirmationPage::new, confirmation::search_hits),
        page!(log::ID, LogPage::new, log::search_hits),
        page!(presentation_assistant::ID, PresentationAssistantPage::new, presentation_assistant::search_hits),
        page!(completion::ID, |_| CompletionPage, completion::search_hits),
        page!(completion::POPUP_ID, CompletionPopupPage::new, completion::popup_search_hits),
        page!(general::ID, GeneralPage::new, general::search_hits),
        page!(diff::ID, DiffPage::new, diff::search_hits),
        page!(updates::ID, UpdatesPage::new, updates::search_hits),
        page!(sticky_lines::ID, StickyLinesPage::new, sticky_lines::search_hits),
        page!(breadcrumbs::ID, BreadcrumbsPage::new, breadcrumbs::search_hits),
        page!(smart_keys::ID, SmartKeysPage::new, smart_keys::search_hits),
        page!(WEB.id, |cx| LanguageSmartKeysPage::new(&WEB, cx), |cx| WEB.search_hits(cx)),
        page!(YAML.id, |cx| LanguageSmartKeysPage::new(&YAML, cx), |cx| YAML.search_hits(cx)),
        page!(JSON.id, |cx| LanguageSmartKeysPage::new(&JSON, cx), |cx| JSON.search_hits(cx)),
        page!(MARKDOWN.id, |cx| LanguageSmartKeysPage::new(&MARKDOWN, cx), |cx| MARKDOWN.search_hits(cx)),
        page!(folding::ID, CodeFoldingPage::new, folding::search_hits),
        page!(editor_general::ID, EditorGeneralPage::new, editor_general::search_hits),
        page!(code_editing::ID, CodeEditingPage::new, code_editing::search_hits),
        page!(default_exclusions::ID, DefaultExclusionsPage::new, default_exclusions::search_hits),
        page!(file_encodings::ID, FileEncodingsPage::new, file_encodings::search_hits),
        page!(inlay_hints::ID, InlayHintsPage::new, inlay_hints::search_hits),
        page!(live_templates::ID, LiveTemplatesPage::new, live_templates::search_hits),
        page!(postfix_templates::ID, PostfixTemplatesPage::new, postfix_templates::search_hits),
        page!(actions_on_save::ID, ActionsOnSavePage::new, actions_on_save::search_hits),
        page!(advanced::ID, AdvancedSettingsPage::new, advanced::search_hits),
    ]
};

/// The settings search's index of the pages Jolt has ported (`SearchableOptionsRegistrarImpl`).
pub fn search_index(cx: &mut App) -> crate::search::SearchIndex {
    let mut index = crate::search::SearchIndex::default();
    for page in &PORTED {
        for hit in page.search_hits.map(|hits| hits(cx)).into_iter().flatten() {
            index.add(page.id, &hit);
        }
    }
    for page in &color_scheme::PAGES {
        for hit in color_scheme::search_hits(page) {
            index.add(page.id, &hit);
        }
    }
    index
}

/// Whether Jolt has ported the page of a configurable id.
pub fn is_ported(id: &str) -> bool {
    PORTED.iter().any(|page| page.id == id) || color_scheme::PAGES.iter().any(|page| page.id == id)
}

/// The page for a configurable id, if Jolt has ported it.
pub fn create_page(id: &str, cx: &mut App) -> Option<Page> {
    if let Some(info) = color_scheme::PAGES.iter().find(|page| page.id == id) {
        return Some(create(|cx| color_scheme::ColorSchemePage::new(info, cx), cx));
    }
    PORTED.iter().find(|page| page.id == id).map(|page| (page.create)(cx))
}
