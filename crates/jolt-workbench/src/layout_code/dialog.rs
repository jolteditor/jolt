// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/actions/LayoutCodeDialog.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ShowReformatFileDialog.java

//! The Reformat File dialog (`LayoutCodeDialog`), a GUI Designer form: what of the file to reformat, and what else to do to
//! it. IntelliJ's Rearrange code and Do not keep line breaks aren't there, which language servers don't have.

use std::path::Path;

use gpui::{AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, WeakEntity, Window, div};
use jolt_editor::Editor;
use jolt_settings::AppProperties;
use jolt_settings::window_state::dialog_place;
use jolt_ui::Insets;
use jolt_ui::checkbox::{self, CheckBox, RadioGroup};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item};
use jolt_ui::gui_form::{GridForm, bounds, nested_bounds, place};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::titled_separator::TitledSeparator;

use super::{CODE_CLEANUP_KEY, CODE_INSIGHT, LastRun, OPTIMIZE_IMPORTS_KEY, Options, PROCESS_CHANGED_TEXT_KEY, Part, Step, run, selection};
use crate::editor_area::{FileChanges, changes_of};
use crate::language_servers::LanguageServers;
use crate::main_menu::message;

/// `myButtonsPanel.setMinimumSize`.
const MINIMUM_SIZE: gpui::Size<f32> = gpui::Size { width: 400., height: 222. };
/// The form's items: the two panels.
const SCOPE: usize = 0;
const OPTIONS: usize = 1;

/// The radio buttons, from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Changed,
    Selected,
    Whole,
}

impl Scope {
    const ALL: [Self; 3] = [Self::Changed, Self::Selected, Self::Whole];

    fn text(self, cx: &App) -> String {
        let key = match self {
            Self::Changed => "only.vcs.changed.text",
            Self::Selected => "selected.text",
            Self::Whole => "whole.file",
        };
        message(CODE_INSIGHT, &format!("radio.button.reformat.{key}"), &[], cx)
    }
}

struct LayoutCodeDialog {
    scope: Scope,
    has_selection: bool,
    changes: FileChanges,
    /// None where no server can.
    optimizes_imports: Option<bool>,
    cleans_up: Option<bool>,
}

impl LayoutCodeDialog {
    /// `setUpTextRangeMode`.
    fn is_enabled(&self, scope: Scope) -> bool {
        match scope {
            Scope::Changed => self.changes == FileChanges::Some,
            Scope::Selected => self.has_selection,
            Scope::Whole => true,
        }
    }

    /// Why a radio button is disabled.
    fn tooltip(&self, scope: Scope) -> Option<&'static str> {
        match scope {
            Scope::Selected if !self.has_selection => Some("tooltip.no.text.selected.in.editor"),
            Scope::Changed if self.changes == FileChanges::NoRepository => Some("tooltip.file.not.under.vcs.root"),
            Scope::Changed if !self.is_enabled(scope) => Some("tooltip.file.was.not.changed.since.last.revision"),
            _ => None,
        }
    }

    fn texts(cx: &App) -> (String, String) {
        let text = |key: &str| message(CODE_INSIGHT, key, &[], cx);
        (text("checkbox.optimize.imports"), text("checkbox.code.cleanup"))
    }

    fn form(&self, window: &Window, cx: &App) -> GridForm {
        let both = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
        let button = |row: usize, text: &str| {
            let size = jolt_ui::Size::new(CheckBox::width(text, window, cx) as i32, checkbox::HEIGHT as i32);
            Item::new(C::new(row, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, both, C::SIZEPOLICY_FIXED), size, size)
        };
        // `IdeBorderFactory.PlainSmallWithoutIndent`.
        let (top, _, bottom) = TitledSeparator::border_insets(cx);
        let insets = Insets { top: top as i32, left: 0, bottom: bottom as i32, right: 0 };
        let panel = |row: usize, layout: GridLayoutManager, items: Vec<Item>| {
            Item::grid(C::new(row, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, both, both), GridPanel { layout, insets, items })
        };
        let grid = |rows: usize, columns: usize| GridLayoutManager::with_margin_and_gaps(rows, columns, Insets::all(0), -1, -1);
        let (optimize, clean_up) = Self::texts(cx);
        let radios = Scope::ALL.iter().enumerate().map(|(row, scope)| button(row, &scope.text(cx))).collect();
        let options = vec![button(0, &optimize).with_visible(self.optimizes_imports.is_some()), button(1, &clean_up)];
        GridForm::new(
            3,
            1,
            vec![
                panel(0, grid(3, 1), radios),
                panel(1, grid(2, 2), options),
                Item::spacer(C::new(2, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_VERTICAL, 1, C::SIZEPOLICY_WANT_GROW)),
            ],
        )
    }

    fn radio(&self, scope: Scope, group: &RadioGroup, cx: &Context<Self>) -> AnyElement {
        let id = match scope {
            Scope::Changed => "reformat-changed",
            Scope::Selected => "reformat-selected",
            Scope::Whole => "reformat-whole",
        };
        let choose = cx.listener(move |this, _: &bool, _, cx| {
            this.scope = scope;
            cx.notify();
        });
        let radio = CheckBox::radio(id, scope.text(cx), self.scope == scope)
            .enabled(self.is_enabled(scope))
            .in_group(group)
            .on_toggle(move |on, window, cx| choose(&on, window, cx));
        with_tooltip(id, self.tooltip(scope).map(|key| message(CODE_INSIGHT, key, &[], cx)), radio)
    }

    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = self.form(window, cx).layout(area);
        let title = |panel: usize, key: &str| {
            let bounds = bounds(&layout, panel);
            let width = bounds.map_or(0., |bounds| bounds.width as f32);
            place(bounds, TitledSeparator::new(message(CODE_INSIGHT, key, &[], cx)).render_border(width, window, cx))
        };
        let group = RadioGroup::default();
        let titles = [title(SCOPE, "reformat.scope.panel"), title(OPTIONS, "reformat.options.panel")];
        let (optimize, clean_up) = Self::texts(cx);
        let set_imports = cx.listener(|this, on: &bool, _, cx| {
            this.optimizes_imports = Some(*on);
            cx.notify();
        });
        let set_clean_up = cx.listener(|this, on: &bool, _, cx| {
            this.cleans_up = Some(*on);
            cx.notify();
        });
        let imports = self.optimizes_imports.map(|on| {
            CheckBox::new("reformat-imports", optimize, on).on_toggle(move |on, window, cx| set_imports(&on, window, cx)).into_any_element()
        });
        let clean_up = CheckBox::new("reformat-clean-up", clean_up, self.cleans_up.unwrap_or_default())
            .enabled(self.cleans_up.is_some())
            .on_toggle(move |on, window, cx| set_clean_up(&on, window, cx));
        let why = self.cleans_up.is_none().then(|| "The file's language servers can't clean up code".to_owned());
        let clean_up = with_tooltip("reformat-clean-up", why, clean_up);
        div()
            .relative()
            .size_full()
            .children(titles.into_iter().flatten())
            .children(
                Scope::ALL
                    .into_iter()
                    .enumerate()
                    .filter_map(|(row, scope)| place(nested_bounds(&layout, SCOPE, row), self.radio(scope, &group, cx))),
            )
            .children(imports.and_then(|imports| place(nested_bounds(&layout, OPTIONS, 0), imports)))
            .children(place(nested_bounds(&layout, OPTIONS, 1), clean_up))
    }

    /// `saveCurrentConfiguration`.
    fn save(&self) {
        if let Some(on) = self.optimizes_imports {
            AppProperties::set(OPTIMIZE_IMPORTS_KEY, on.into());
        }
        if let Some(on) = self.cleans_up {
            AppProperties::set(CODE_CLEANUP_KEY, on.into());
        }
        if self.scope != Scope::Selected && self.is_enabled(Scope::Changed) {
            AppProperties::set(PROCESS_CHANGED_TEXT_KEY, (self.scope == Scope::Changed).into());
        }
    }
}

/// `setToolTipText`, which the New UI shows as a help tooltip.
fn with_tooltip(id: &'static str, text: Option<String>, control: CheckBox) -> AnyElement {
    use gpui::InteractiveElement as _;
    match text {
        Some(text) => {
            let id = gpui::ElementId::from((id, 0usize));
            HelpTooltip::new(text).wrap(div().id(id.clone()).size_full().child(control), id).into_any_element()
        }
        None => control.into_any_element(),
    }
}

impl Render for LayoutCodeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

/// `ShowReformatFileDialog`: asks, and then reformats.
pub(crate) fn show(servers: &WeakEntity<LanguageServers>, path: &Path, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
    let text = editor.read(cx).document().clone();
    let changes = {
        let path = path.to_path_buf();
        cx.background_spawn(async move { changes_of(&path, &text.contents()) })
    };
    let (servers, path) = (servers.clone(), path.to_path_buf());
    window
        .spawn(cx, async move |cx| {
            let changes = changes.await;
            cx.update(|window, cx| open(servers, &path, editor, changes, window, cx)).ok();
        })
        .detach();
}

fn open(
    servers: WeakEntity<LanguageServers>,
    path: &Path,
    editor: Entity<Editor>,
    changes: FileChanges,
    window: &mut Window,
    cx: &mut App,
) {
    let Ok((root, imports, clean_up)) = servers.read_with(cx, |servers, _| {
        let can = |step: Step| servers.clients_of(path).any(|client| step.can(client));
        (servers.root().to_path_buf(), can(Step::OptimizeImports), can(Step::CleanUp))
    }) else {
        return;
    };
    let last = LastRun::load();
    let selected = selection(&editor, cx);
    let scope = match selected {
        Some(_) => Scope::Selected,
        None if last.only_changes && changes == FileChanges::Some => Scope::Changed,
        None => Scope::Whole,
    };
    let content = cx.new(|_| LayoutCodeDialog {
        scope,
        has_selection: selected.is_some(),
        changes,
        optimizes_imports: imports.then_some(last.optimizes_imports),
        cleans_up: clean_up.then_some(last.cleans_up),
    });
    let preferred = content.read(cx).form(window, cx).preferred_size();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let options = DialogOptions {
        content_min_size: Some(MINIMUM_SIZE),
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default(message(CODE_INSIGHT, "reformat.code.accept.button.text", &[], cx)),
        ],
        help: true,
        place: Some(dialog_place(&root, "LayoutCode", window, cx)),
        ..DialogOptions::new(
            message(CODE_INSIGHT, "dialog.title.reformat.file.0", &[&name], cx),
            content.clone(),
            preferred.max(&MINIMUM_SIZE),
        )
    };
    let (path, handle) = (path.to_path_buf(), window.window_handle());
    let close = move |closed: DialogResult, cx: &mut App| {
        if closed != DialogResult::Button(1) {
            return;
        }
        let dialog = content.read(cx);
        dialog.save();
        let part = match (dialog.scope, selected) {
            (Scope::Changed, _) => Part::Changed,
            (Scope::Selected, Some(range)) => Part::Selected(range),
            _ => Part::Whole,
        };
        let options = Options {
            part,
            optimizes_imports: dialog.optimizes_imports.unwrap_or_default(),
            cleans_up: dialog.cleans_up.unwrap_or_default(),
        };
        handle.update(cx, |_, window, cx| run(servers, path, editor, options, window, cx)).ok();
    };
    DialogWrapper::open(options, window, close, cx);
}
