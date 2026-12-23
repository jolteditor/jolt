// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/hints/settings/InlaySettingsConfigurable.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hints/settings/InlaySettingsPanel.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/settings/CodeVisionGlobalSettingsProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/codeVision/settings/CodeVisionGroupDefaultSettingModel.kt
// - platform/lsp-impl/src/impl/features/codeLens/LspCodeVisionGroupSettingProvider.kt

//! Editor | Inlay Hints: the kinds of hints in a tree with check boxes, and the selected one's description and options.
//! Jolt has those of the language servers: their code lenses. Their inlay hints aren't in IntelliJ's page either.

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div,
    px,
};
use jolt_editor::GeneralSettings;
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree};
use jolt_ui::combo_box::ComboBox;
use jolt_ui::form::Spinner;
use jolt_ui::form_layout::DEFAULT_GAP;
use jolt_ui::int_text_field;
use jolt_ui::splitter::Splitter;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::tree::TreeNode;
use jolt_ui::wrapped_text::{Run, WrappedText};
use serde_json::json;

use super::editor_general::field;
use crate::AppProperties;
use crate::form::{Cell, Row, layout};
use crate::text::message;

pub const ID: &str = "inlay.hints";

const APPLICATION: &str = "messages.ApplicationBundle";
const CODE_VISION: &str = "messages.CodeVisionBundle";
const LSP: &str = "messages.LspBundle";

/// The splitter's proportion key and its default.
const PROPORTION_KEY: &str = "inlay.settings.proportion.key";
const PROPORTION: f32 = 0.45;
/// `Splitter`'s divider.
const DIVIDER: f32 = 7.;
/// The right panel's `insets 0 10 0 0, gapy 20`.
const PANEL_LEFT: f32 = 10.;
const PANEL_GAP: f32 = 20.;
/// `spinner(1..10, 1)`.
const COUNTS: std::ops::RangeInclusive<i64> = 1..=10;

/// `InlayHintsSettings.getLastViewedProviderId`, and the only provider's id (`getProviderId`).
const LAST_VIEWED_KEY: &str = "inlay.hints.last.viewed.provider";
const SERVER_LENSES_ID: &str = "any.LspCodeVisionProvider";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Node {
    CodeVision,
    ServerLenses,
}

const NODES: [Node; 2] = [Node::CodeVision, Node::ServerLenses];

impl Node {
    fn name(self, cx: &mut App) -> SharedString {
        match self {
            Self::CodeVision => message(APPLICATION, "settings.hints.new.group.code.vision", cx),
            Self::ServerLenses => message(LSP, "codeLens.LspCodeVisionProvider.name", cx),
        }
    }

    fn description(self, cx: &mut App) -> SharedString {
        match self {
            Self::CodeVision => message(APPLICATION, "settings.hints.new.group.code.vision.description", cx),
            Self::ServerLenses => message(LSP, "codeLens.LspCodeVisionProvider.description", cx),
        }
    }

    /// Whether the settings check the node (`reset`).
    fn is_on(self, settings: &GeneralSettings) -> bool {
        match self {
            Self::CodeVision => settings.code_vision,
            Self::ServerLenses => settings.server_lenses && settings.code_vision && settings.inlay_hints,
        }
    }
}

/// `InlaySettingsPanel`.
pub struct InlayHintsPage {
    tree: Entity<CheckboxTree<Node>>,
    above: Entity<TextField>,
    next_to: Entity<TextField>,
    default_position: Entity<ComboBox>,
    position: Entity<ComboBox>,
    width: f32,
    _subscriptions: [Subscription; 3],
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    NODES.into_iter().flat_map(|node| [node.name(cx), node.description(cx)]).collect()
}

fn positions(names: &[&str], cx: &mut App) -> Vec<SharedString> {
    names.iter().map(|name| message(CODE_VISION, &format!("codeLens.entry.position.{name}"), cx)).collect()
}

impl InlayHintsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let names = NODES.map(|node| node.name(cx));
        let tree = cx.new(|cx| {
            let policy = CheckPolicy { check_children: true, uncheck_children: true, check_parents: true, uncheck_parents: false };
            let roots = vec![TreeNode::branch(Node::CodeVision, vec![TreeNode::leaf(Node::ServerLenses)])];
            CheckboxTree::new(roots, policy, move |node| names[*node as usize].clone(), cx)
        });
        let rows = tree.read(cx).tree().clone();
        rows.update(cx, |rows, _| rows.set_search_expands(true));
        if AppProperties::get(LAST_VIEWED_KEY).is_some_and(|id| id == SERVER_LENSES_ID) {
            rows.update(cx, |rows, cx| rows.reveal_path(Node::ServerLenses, cx));
        }
        let settings = GeneralSettings::get(cx);
        let above = field(&settings.lenses_above.to_string(), cx);
        let (top_or_right, any) = (positions(&["top", "right"], cx), positions(&["top", "right", "default"], cx));
        let subscriptions = [
            cx.observe(&tree, |_, _, cx| cx.notify()),
            cx.subscribe(&rows, |_, rows, event: &jolt_ui::tree::TreeEvent<Node>, cx| {
                if let jolt_ui::tree::TreeEvent::SelectionChanged(_) = event {
                    let id = if rows.read(cx).selected() == Some(&Node::ServerLenses) { SERVER_LENSES_ID } else { "" };
                    AppProperties::set(LAST_VIEWED_KEY, json!(id));
                    cx.notify();
                }
            }),
            cx.subscribe(&above, |_, _, _: &TextFieldEvent, cx| cx.notify()),
        ];
        let mut page = Self {
            tree,
            above,
            next_to: field("5", cx),
            default_position: cx.new(|cx| ComboBox::new(top_or_right, 0, cx)),
            position: cx.new(|cx| ComboBox::new(any, 2, cx)),
            width: 0.,
            _subscriptions: subscriptions,
        };
        page.reset(cx);
        page
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn lenses_above(&self, cx: &App) -> Option<u32> {
        int_text_field::value(&self.above, None, cx)
            .and_then(|count| u32::try_from(i64::from(count).clamp(*COUNTS.start(), *COUNTS.end())).ok())
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = GeneralSettings::get(cx);
        let tree = self.tree.read(cx);
        NODES.iter().any(|node| tree.is_checked(node) != node.is_on(&settings))
            || self.lenses_above(cx).is_some_and(|count| count != settings.lenses_above)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let mut settings = GeneralSettings::get(cx);
        let tree = self.tree.read(cx);
        // The toggle for all hints leaves what is checked here alone (`hintsEnabledGlobally`).
        if settings.inlay_hints || tree.is_checked(&Node::ServerLenses) {
            settings.code_vision = tree.is_checked(&Node::CodeVision);
            settings.server_lenses = tree.is_checked(&Node::ServerLenses);
        }
        settings.lenses_above = self.lenses_above(cx).unwrap_or(settings.lenses_above);
        cx.set_global(settings);
        cx.refresh_windows();
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let settings = GeneralSettings::get(cx);
        self.tree.update(cx, |tree, cx| {
            for node in NODES {
                tree.set_checked(node, node.is_on(&settings), cx);
            }
        });
        self.above.update(cx, |field, cx| field.set_text(&settings.lenses_above.to_string(), cx));
        cx.notify();
    }

    /// `updateRightPanel`.
    fn render_details(&self, node: Node, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let combo = |combo: &Entity<ComboBox>, window: &Window, cx: &App| {
            Cell::combo(combo.clone(), combo.read(cx).preferred_width(window, cx)).unported()
        };
        let spinner = |field: &Entity<TextField>, window: &Window, cx: &App| {
            let (min, max) = COUNTS.into_inner();
            Cell::field(Spinner::new(field.clone(), min, max), Spinner::width(max, window, cx))
        };
        let label = |key: &str, cx: &mut App| message(CODE_VISION, &format!("CodeLensGlobalSettingsProvider.{key}.description"), cx);
        let rows = match node {
            Node::CodeVision => vec![
                Row::labeled(label("defaultPosition", cx), vec![combo(&self.default_position, window, cx)]),
                Row::labeled(label("visibleMetricsAbove", cx), vec![spinner(&self.above, window, cx)]),
                Row::labeled(label("visibleMetricsNext", cx), vec![spinner(&self.next_to, window, cx).unported()]),
            ],
            Node::ServerLenses => {
                let position = message(CODE_VISION, "CodeVisionConfigurable.column.name.position", cx);
                vec![Row::new(vec![Cell::label(position, window, cx).gap(DEFAULT_GAP), combo(&self.position, window, cx)])]
            }
        };
        let (form, _, height) = layout(rows, None, window, cx);
        let description = node.description(cx);
        let theme = cx.theme();
        let mut font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        font.weight = FontWeight::NORMAL;
        let run = Run::new(description, font, theme.color_or("Label.foreground", 0xD1D3D9));
        div()
            .pl(px(PANEL_LEFT))
            .flex()
            .flex_col()
            .gap(px(PANEL_GAP))
            .child(WrappedText::new(vec![run], width - PANEL_LEFT, theme.ui_font_size))
            .child(div().relative().w_full().h(px(height)).child(form))
    }
}

impl Render for InlayHintsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let proportion = AppProperties::get(PROPORTION_KEY).and_then(|value| value.as_f64()).map_or(PROPORTION, |value| value as f32);
        let selected = self.tree.read(cx).tree().read(cx).selected().copied();
        let (first, divider) = jolt_ui::splitter::layout_with_divider(self.width, proportion, 0., 0., DIVIDER);
        let details = selected.map(|node| self.render_details(node, self.width - first - divider, window, cx));
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        // `DarculaScrollPaneBorder`.
        let outline = jolt_ui::java2d::RectOutline::new(window.scale_factor());
        let tree = div().relative().size_full().p(px(1.)).child(self.tree.clone()).children(outline.elements(border));
        Splitter::new("inlay-hints-splitter", false, proportion, tree, div().size_full().children(details))
            .divider(DIVIDER, div())
            .on_moved(|proportion, _| AppProperties::set(PROPORTION_KEY, json!(proportion)))
    }
}
