// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptions.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptionsModel.kt

//! The editor color schemes as the settings dialog edits them: one model for all the color pages and the Appearance page's box.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, WeakEntity};
use jolt_theme::{EditorColorsScheme, Os, SchemeGroup, SchemeOrigin, UserSchemes};
use jolt_ui::{ActiveTheme as _, ColorSchemes, SchemesOfThemes, Theme};

/// What the color of a key is for (`ColorDescriptor.Kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorKind {
    Foreground,
    Background,
    BackgroundWithTransparency,
}

/// What a key holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKind {
    Attributes,
    Color(ColorKind),
}

/// An option of a color page (`AttributesDescriptor`, `ColorDescriptor`): its name, after those of its groups and `//`, and key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchemeOption {
    pub path: &'static str,
    pub key: &'static str,
    pub kind: OptionKind,
}

pub const fn attributes(path: &'static str, key: &'static str) -> SchemeOption {
    SchemeOption { path, key, kind: OptionKind::Attributes }
}

pub const fn color(path: &'static str, key: &'static str, kind: ColorKind) -> SchemeOption {
    SchemeOption { path, key, kind: OptionKind::Color(kind) }
}

/// The scheme in place of a deleted one (`selectDefaultScheme`).
const DEFAULT_SCHEME: &str = "Default";

pub struct ColorSchemesModel {
    /// The schemes as edited.
    schemes: UserSchemes,
    selected: Arc<EditorColorsScheme>,
    /// The new schemes as they began: their options count as changed from there.
    begun: HashMap<String, Arc<EditorColorsScheme>>,
    /// The scheme the editors used when the model last looked.
    in_use: String,
    /// See [`Self::choice`].
    choice: usize,
    _theme: Subscription,
}

/// The open model, which lives as long as a page that shows it (`ColorAndFontOptionsModel.getInstance`).
struct Shared(WeakEntity<ColorSchemesModel>);

impl Global for Shared {}

fn load(schemes: &UserSchemes, name: &str) -> Arc<EditorColorsScheme> {
    let scheme = schemes.load(name, Os::current()).or_else(|error| {
        log::warn!("cannot edit the color scheme {name:?}: {error}");
        schemes.load(DEFAULT_SCHEME, Os::current())
    });
    Arc::new(scheme.unwrap_or_default().editable())
}

impl ColorSchemesModel {
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(model) = cx.try_global::<Shared>().and_then(|shared| shared.0.upgrade()) {
            return model;
        }
        let model = cx.new(Self::new);
        cx.set_global(Shared(model.downgrade()));
        model
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let schemes = (*ColorSchemes::get(cx)).clone();
        let in_use = cx.theme().editor_scheme().name.clone();
        // `editorColorSchemeChanged`: another scheme chosen elsewhere starts anew.
        let theme = cx.observe_global::<Theme>(|this: &mut Self, cx| {
            if this.in_use != cx.theme().editor_scheme().name {
                this.reset(cx);
            }
        });
        Self { selected: load(&schemes, &in_use), schemes, begun: HashMap::new(), in_use, choice: 0, _theme: theme }
    }

    /// Which choice of a scheme this is: the pages start anew with another one (`schemeChanged`).
    pub fn choice(&self) -> usize {
        self.choice
    }

    /// The scheme chosen, as edited.
    pub fn selected(&self) -> &Arc<EditorColorsScheme> {
        &self.selected
    }

    /// What the options of the scheme chosen count as changed from: the original of a changed copy, else the scheme as it was
    /// when the settings were opened (`myBaselineAttributes`).
    pub fn baseline<'a>(&'a self, cx: &'a App) -> &'a EditorColorsScheme {
        let scheme = &self.selected;
        let saved = || cx.try_global::<ColorSchemes>().and_then(|schemes| schemes.0.get(&scheme.name));
        scheme.original().or_else(|| self.begun.get(&scheme.name).or_else(saved).map(|scheme| &**scheme)).unwrap_or(scheme)
    }

    /// The schemes as the lists show them.
    pub fn groups(&self) -> Vec<SchemeGroup> {
        jolt_theme::shown_editor_schemes(&self.schemes, Os::current())
    }

    /// Whether a scheme has changes to restore (`differsFromDefault`).
    pub fn differs(&self, name: &str) -> bool {
        self.schemes.get(name).is_some_and(|scheme| scheme.differs_from_original())
    }

    /// Whether a scheme can be renamed and deleted (`canDeleteScheme`).
    pub fn is_own(&self, name: &str) -> bool {
        self.schemes.get(name).is_some_and(|scheme| scheme.origin == SchemeOrigin::User)
    }

    pub fn select(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.selected.name != name {
            self.selected = load(&self.schemes, name);
            self.chosen(cx);
        }
    }

    fn chosen(&mut self, cx: &mut Context<Self>) {
        self.choice += 1;
        cx.notify();
    }

    /// Changes the scheme chosen.
    pub fn edit(&mut self, change: impl FnOnce(&mut EditorColorsScheme), cx: &mut Context<Self>) {
        let mut scheme = (*self.selected).clone();
        change(&mut scheme);
        self.put(scheme, cx);
    }

    fn put(&mut self, scheme: EditorColorsScheme, cx: &mut Context<Self>) {
        self.selected = Arc::new(scheme.clone());
        if scheme.is_unchanged_copy() {
            self.schemes.remove(&scheme.name);
        } else {
            self.schemes.put(scheme);
        }
        cx.notify();
    }

    /// Copies the scheme chosen under another name and chooses the copy (`saveSchemeAs`).
    pub fn duplicate(&mut self, name: &str, cx: &mut Context<Self>) {
        self.add(self.selected.copy_as(name), cx);
    }

    /// Adds a new scheme and chooses it (`addImportedScheme`).
    pub fn add(&mut self, scheme: EditorColorsScheme, cx: &mut Context<Self>) {
        self.begun.insert(scheme.name.clone(), Arc::new(scheme.clone()));
        self.put(scheme, cx);
        self.chosen(cx);
    }

    /// `ColorSchemeActions.renameScheme`: copies the scheme and deletes the one before.
    pub fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        let old = self.selected.name.clone();
        self.duplicate(name, cx);
        self.remove(&old);
    }

    fn remove(&mut self, name: &str) {
        self.schemes.remove(name);
        self.begun.remove(name);
    }

    /// Deletes the scheme chosen and chooses the default one (`removeScheme`).
    pub fn delete(&mut self, cx: &mut Context<Self>) {
        self.remove(&self.selected.name.clone());
        self.selected = load(&self.schemes, DEFAULT_SCHEME);
        self.chosen(cx);
    }

    /// Takes the changes of the scheme chosen back, at once also in the scheme in use (`resetSchemeToOriginal`).
    pub fn restore(&mut self, cx: &mut Context<Self>) {
        self.edit(EditorColorsScheme::reset_to_original, cx);
        let mut saved = (*ColorSchemes::get(cx)).clone();
        saved.remove(&self.selected.name);
        crate::storage::save_color_schemes(saved, &self.in_use.clone(), cx);
        self.chosen(cx);
    }

    /// The scheme chosen as an exporter gets it: without the changes that aren't applied yet (`ColorSchemeActions.exportScheme`).
    pub fn exported(&self, cx: &App) -> Arc<EditorColorsScheme> {
        let name = &self.selected.name;
        let begun = self.begun.get(name).cloned();
        ColorSchemes::get(cx).get(name).cloned().or(begun).unwrap_or_else(|| load(&UserSchemes::default(), name))
    }

    /// Whether another scheme is chosen than the one in use.
    pub fn is_switched(&self, cx: &App) -> bool {
        self.selected.name != cx.theme().editor_scheme().name
    }

    /// Whether one of these options isn't applied yet in some scheme, but for those that are deleted.
    pub fn has_changes(&self, options: &[SchemeOption], cx: &App) -> bool {
        let saved = ColorSchemes::get(cx);
        let is_another = |now: &EditorColorsScheme, then: &EditorColorsScheme| options.iter().any(|option| !option.is_same(now, then));
        let edited = self.schemes.all().any(|scheme| {
            let then = saved.get(&scheme.name).or_else(|| self.begun.get(&scheme.name)).map(|scheme| &**scheme);
            then.or_else(|| scheme.original()).is_some_and(|then| is_another(scheme, then))
        });
        // Those that are as they were made again.
        let restored = |scheme: &&Arc<EditorColorsScheme>| self.schemes.get(&scheme.name).is_none();
        edited || saved.all().filter(restored).any(|scheme| scheme.original().is_some_and(|original| is_another(scheme, original)))
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.is_switched(cx) || !self.schemes.is_same(&ColorSchemes::get(cx))
    }

    /// Uses the schemes as edited and the one chosen. With `change_theme` it offers another theme for a scheme that is dark where
    /// the theme is light, or the other way around (`setShouldChangeLafIfNecessary`).
    pub fn apply(&mut self, change_theme: bool, cx: &mut Context<Self>) {
        let (old, name) = (std::mem::replace(&mut self.in_use, self.selected.name.clone()), self.selected.name.clone());
        crate::storage::save_color_schemes(self.schemes.clone(), &name, cx);
        self.begun.clear();
        if old != name {
            if change_theme {
                crate::change_theme::change_theme_if_necessary(&old, &name, cx);
            } else {
                SchemesOfThemes::remember(&name, cx);
            }
        }
        cx.notify();
    }

    /// Takes the changes back.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.schemes = (*ColorSchemes::get(cx)).clone();
        self.in_use = cx.theme().editor_scheme().name.clone();
        self.selected = load(&self.schemes, &self.in_use);
        self.begun.clear();
        self.chosen(cx);
    }
}
