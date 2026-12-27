// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/SchemesPanel.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorSchemeActions.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/AbstractSchemeActions.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/SchemesCombo.java
// - platform/platform-impl/src/com/intellij/ide/ui/EditorSchemesPanel.kt

//! The row to choose an editor color scheme in, which the Color Scheme pages and the Appearance page have.

use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription, Window};
use jolt_theme::{ImportError, Os};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::tool_window_balloon::MessageType;
use jolt_ui::{ActiveTheme as _, Theme};

use super::ColorSchemesModel;
use crate::pages::GoToPage;
use crate::schemes_panel::{Scheme, SchemeActions, SchemeLink, SchemesEvent, SchemesPanel, SchemesStyle, unique_name};
use crate::text::text;
use crate::theme_sync::ThemeSync;

const APPLICATION: &str = "messages.ApplicationBundle";
const IDE: &str = "messages.IdeBundle";

pub struct ColorSchemesPanel {
    panel: Entity<SchemesPanel>,
    model: Entity<ColorSchemesModel>,
    /// On the Appearance page, which only chooses one (`EditorSchemesPanel`).
    only_chooses: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GoToPage> for ColorSchemesPanel {}

/// Why a file wasn't imported (`SchemeImportException`), or nothing if there is no more to say.
fn import_problem(error: ImportError) -> &'static str {
    match error {
        ImportError::Invalid => "",
        ImportError::NoName => "Scheme 'name' attribute is missing.",
    }
}

impl ColorSchemesPanel {
    pub fn new(only_chooses: bool, cx: &mut Context<Self>) -> Self {
        let model = ColorSchemesModel::shared(cx);
        let application = |key: &str| text(APPLICATION, key, &[], cx);
        let style = SchemesStyle {
            label: Some(match only_chooses {
                true => text(IDE, "combobox.editor.color.scheme", &[], cx),
                false => format!("{}:", application("editbox.scheme.type.name")).into(),
            }),
            bold_if_fixed: false,
            marks_changed: true,
            actions: if only_chooses { SchemeActions::Transfer } else { SchemeActions::EditAndTransfer },
            help: (!only_chooses).then(|| application("editbox.scheme.context.help.label")),
        };
        let panel = cx.new(|cx| SchemesPanel::new(style, cx));
        let subscriptions = vec![
            cx.subscribe(&panel, Self::scheme_event),
            cx.observe(&model, |this, _, cx| this.show(cx)),
            cx.observe_global::<Theme>(Self::show),
            cx.observe_global::<ThemeSync>(Self::show),
        ];
        let mut this = Self { panel, model, only_chooses, _subscriptions: subscriptions };
        this.show(cx);
        this
    }

    pub fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        self.panel.read(cx).minimum_width(window, cx)
    }

    /// Its width up to the actions.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        self.panel.read(cx).width(window, cx)
    }

    /// Shows the schemes with the one chosen (`SchemesCombo.resetGroupedSchemes`): a line between their groups, a title above the
    /// user's own, and which is the theme's.
    fn show(&mut self, cx: &mut Context<Self>) {
        let default = cx.theme().own_editor_scheme().to_owned();
        let title = text(IDE, "combobox.list.custom.section.title", &[], cx);
        let model = self.model.read(cx);
        let mut schemes: Vec<Scheme> = Vec::new();
        for group in model.groups() {
            let separator = match group.custom {
                true => Some(title.clone()),
                false => (!schemes.is_empty()).then(SharedString::default),
            };
            for (index, scheme) in group.schemes.into_iter().enumerate() {
                schemes.push(Scheme {
                    own: model.is_own(&scheme.name),
                    restorable: !model.is_own(&scheme.name),
                    differs: model.differs(&scheme.name),
                    is_default: scheme.name == default,
                    separator: separator.clone().filter(|_| index == 0),
                    name: scheme.name.into(),
                    display_name: scheme.shown.into(),
                    ..Scheme::default()
                });
            }
        }
        let chosen = &model.selected().name;
        let selected = schemes.iter().position(|scheme| scheme.name == chosen.as_str()).unwrap_or(0);
        // `isSchemesPanelEnabled`: not while the system chooses.
        let enabled = !ThemeSync::get(cx).enabled;
        let application = |key: &str| text(APPLICATION, key, &[], cx);
        let link = (!self.only_chooses).then(|| match enabled {
            true => SchemeLink { text: application("link.editor.scheme.change.ide.theme"), comment: None },
            false => SchemeLink {
                text: application("link.editor.scheme.configure"),
                comment: Some(application("link.editor.scheme.configure.description")),
            },
        });
        self.panel.update(cx, |panel, cx| {
            panel.set_schemes(schemes, selected, None, cx);
            panel.set_enabled(enabled, link, cx);
        });
    }

    fn scheme_event(&mut self, panel: Entity<SchemesPanel>, event: &SchemesEvent, cx: &mut Context<Self>) {
        match event {
            SchemesEvent::Selected(index) => {
                let Some(name) = panel.read(cx).name(*index) else { return };
                self.model.update(cx, |model, cx| model.select(&name, cx));
            }
            SchemesEvent::Duplicate(name) => self.model.update(cx, |model, cx| model.duplicate(name, cx)),
            SchemesEvent::Rename(name) => self.model.update(cx, |model, cx| model.rename(name, cx)),
            SchemesEvent::Delete => self.model.update(cx, |model, cx| model.delete(cx)),
            SchemesEvent::Reset => Self::in_window(cx, Self::restore),
            SchemesEvent::Export => self.export(cx),
            SchemesEvent::Import => self.import(cx),
            SchemesEvent::Link => cx.emit(GoToPage("preferences.lookFeel")),
            SchemesEvent::Edit => cx.emit(GoToPage(super::ID)),
        }
    }

    fn in_window(cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let this = cx.entity();
        cx.defer(move |cx| {
            cx.with_window(this.entity_id(), |window, cx| this.update(cx, |this, cx| then(this, window, cx)));
        });
    }

    /// `resetScheme`: once confirmed.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = AlertOptions {
            title: text(APPLICATION, "color.scheme.reset.title", &[], cx),
            message: text(APPLICATION, "color.scheme.reset.message", &[], cx),
            options: vec!["OK".into(), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let model = self.model.downgrade();
        let answered = move |choice: Option<usize>, cx: &mut App| {
            if choice == Some(0) {
                model.update(cx, |model, cx| model.restore(cx)).ok();
            }
        };
        AlertDialog::show(options, window, answered, cx);
    }

    fn show_status(&mut self, message: SharedString, kind: MessageType, cx: &mut Context<Self>) {
        Self::in_window(cx, move |this, window, cx| {
            this.panel.update(cx, |panel, cx| panel.show_status(message, kind, window, cx));
        });
    }

    /// `exportScheme`: into a file that the user chooses, at first in the home folder.
    fn export(&mut self, cx: &mut Context<Self>) {
        let scheme = self.model.read(cx).exported(cx);
        let folder = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let chosen = cx.prompt_for_new_path(&folder, Some(&jolt_theme::exported_file_name(&scheme.name)));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            let written = std::fs::write(&path, jolt_theme::export_scheme(&scheme));
            this.update(cx, |this, cx| {
                let kind = text(APPLICATION, "editbox.scheme.type.name", &[], cx);
                let (message, message_kind) = match written {
                    Ok(()) => {
                        let arguments: [&str; 3] = [&scheme.name, &kind, &path.to_string_lossy()];
                        (text(APPLICATION, "scheme.exporter.ui.scheme.exported.message", &arguments, cx), MessageType::Info)
                    }
                    Err(error) => {
                        let error = error.to_string();
                        (text(APPLICATION, "scheme.exporter.ui.export.failed", &[&error], cx), MessageType::Error)
                    }
                };
                this.show_status(message, message_kind, cx);
            })
            .ok();
        })
        .detach();
    }

    /// `importScheme`: from a file that the user chooses.
    fn import(&mut self, cx: &mut Context<Self>) {
        let options = gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None, directory: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.import_file(&path, cx)).ok();
        })
        .detach();
    }

    /// `doImport`: adds the scheme with a name of its own.
    fn import_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let shown = path.to_string_lossy();
        let read = std::fs::read_to_string(path).map_err(|_| ImportError::Invalid);
        match read.and_then(|content| jolt_theme::import_scheme(&content, Os::current())) {
            Ok(scheme) => {
                let name = unique_name(&scheme.name, |name| self.panel.read(cx).has(name));
                self.model.update(cx, |model, cx| model.add(scheme.copy_as(&name), cx));
                let message = text(APPLICATION, "settings.editor.scheme.import.success", &[&shown, &name], cx);
                self.show_status(message, MessageType::Info, cx);
            }
            Err(error) => {
                let message = text(APPLICATION, "settings.editor.scheme.import.failure", &[&shown], cx);
                let message = format!("{message} {}", import_problem(error));
                self.show_status(message.trim_end().to_owned().into(), MessageType::Error, cx);
            }
        }
    }
}

impl Render for ColorSchemesPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.panel.clone()
    }
}
