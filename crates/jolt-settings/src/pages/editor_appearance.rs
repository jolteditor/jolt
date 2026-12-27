// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/application/options/editor/EditorAppearanceConfigurable.kt
// - xml/impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeHighlightingConfigurable.kt

//! Editor | General | Appearance (`EditorAppearanceConfigurable`): the caret, code structure and
//! presentation options. Caret blinking, line numbers, the right margin and rounded highlighting
//! reach the editor; the other options are kept for when Jolt has them.

use gpui::{
    App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_editor::settings::BLINK_PERIOD_RANGE;
use jolt_editor::{CaretEasing, EditorSettings, TagTree};
use jolt_ui::ActiveTheme as _;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::field_width;
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::spinner::Spinner;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use serde_json::{Map, Value};

use crate::form::{Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::message;

const APPLICATION: &str = "messages.ApplicationBundle";
const IDE: &str = "messages.IdeBundle";
const XML: &str = "messages.XmlBundle";
const CODE_LENS: &str = "checkbox.show.editor.preview.popup";
const TAG_TREE: &str = "settings.enable.html.xml.tag.tree.highlighting";
const LEVELS: &str = "settings.levels.to.highlight";
const OPACITY: &str = "settings.opacity";
/// The levels to highlight, at least and at most.
const LEVEL_RANGE: (i64, i64) = (1, 50);
const OPACITY_STEP: f64 = 0.05;

/// Editor appearance controls and their defaults.
#[derive(Clone, PartialEq)]
pub struct EditorAppearanceOptions {
    pub smooth_blink: bool,
    pub block_caret: bool,
    pub full_line_height_caret: bool,
    pub smooth_caret_movement: bool,
    pub caret_easing: usize,
    pub line_numeration: usize,
    pub method_separators: bool,
    pub indent_guides: bool,
    pub highlight_occurrences: bool,
    /// None follows the theme.
    pub hugging: Option<bool>,
    pub whitespaces: bool,
    pub leading_whitespaces: bool,
    pub inner_whitespaces: bool,
    pub trailing_whitespaces: bool,
    pub selection_whitespaces: bool,
    pub intention_preview: bool,
    pub editor_font_in_hints: bool,
    pub tag_tree: TagTree,
}

impl EditorAppearanceOptions {
    pub(crate) fn apply_to(&self, s: &mut EditorSettings) {
        s.indent_guides = self.indent_guides;
        s.method_separators = self.method_separators;
        s.whitespaces = self.whitespaces;
        s.space_regions = [self.leading_whitespaces, self.inner_whitespaces, self.trailing_whitespaces, self.selection_whitespaces];
        s.numeration = self.line_numeration;
        s.block_caret = self.block_caret;
        s.full_height = self.full_line_height_caret;
        s.smooth_blink = self.smooth_blink;
        s.smooth_caret = self.smooth_caret_movement;
        s.caret_easing = if self.caret_easing == 1 { CaretEasing::Gliding } else { CaretEasing::Snappy };
        s.highlight_occurrences = self.highlight_occurrences;
        s.hugging_highlighting = self.hugging;
        s.editor_font_in_hints = self.editor_font_in_hints;
        s.tag_tree = self.tag_tree;
    }
}
impl Default for EditorAppearanceOptions {
    fn default() -> Self {
        Self {
            smooth_blink: true,
            block_caret: false,
            full_line_height_caret: false,
            smooth_caret_movement: true,
            caret_easing: 0,
            line_numeration: 0,
            method_separators: false,
            indent_guides: true,
            highlight_occurrences: true,
            hugging: None,
            whitespaces: false,
            leading_whitespaces: true,
            inner_whitespaces: true,
            trailing_whitespaces: true,
            selection_whitespaces: true,
            intention_preview: true,
            editor_font_in_hints: false,
            tag_tree: TagTree::default(),
        }
    }
}

impl Global for EditorAppearanceOptions {}

/// `EditorSettingsExternalizable.isShowIntentionPreview`.
pub fn shows_intention_preview(cx: &App) -> bool {
    cx.try_global::<EditorAppearanceOptions>().is_none_or(|options| options.intention_preview)
}

/// `setShowIntentionPreview`, kept for the next start.
pub fn set_shows_intention_preview(shows: bool, cx: &mut App) {
    let mut options = cx.try_global::<EditorAppearanceOptions>().cloned().unwrap_or_default();
    options.intention_preview = shows;
    cx.set_global(options);
    crate::save(cx);
}

macro_rules! json_fields {
    ($($field:ident),*) => {
        impl EditorAppearanceOptions {
            pub fn to_json(&self) -> Map<String, Value> {
                let mut map = Map::new();
                $(map.insert(stringify!($field).into(), Value::Bool(self.$field));)*
                if let Some(hugging) = self.hugging {
                    map.insert("hugging".into(), Value::Bool(hugging));
                }
                map.insert("caret_easing".into(), Value::from(self.caret_easing));
                map.insert("line_numeration".into(), Value::from(self.line_numeration));
                map.insert("tag_tree".into(), Value::Bool(self.tag_tree.enabled));
                map.insert("tag_tree_levels".into(), Value::from(self.tag_tree.levels));
                map.insert("tag_tree_opacity".into(), Value::from(self.tag_tree.opacity));
                map
            }

            pub fn from_json(map: &Map<String, Value>) -> Self {
                let mut options = Self::default();
                $(if let Some(value) = map.get(stringify!($field)).and_then(Value::as_bool) {
                    options.$field = value;
                })*
                options.hugging = map.get("hugging").and_then(Value::as_bool);
                if let Some(value) = map.get("caret_easing").and_then(Value::as_u64) {
                    options.caret_easing = value as usize;
                }
                if let Some(value) = map.get("line_numeration").and_then(Value::as_u64) {
                    options.line_numeration = value as usize;
                }
                if let Some(value) = map.get("tag_tree").and_then(Value::as_bool) {
                    options.tag_tree.enabled = value;
                }
                let number = |key: &str, most: u64| map.get(key).and_then(Value::as_u64).filter(|value| *value <= most);
                if let Some(value) = number("tag_tree_levels", LEVEL_RANGE.1 as u64) {
                    options.tag_tree.levels = value as u32;
                }
                if let Some(value) = number("tag_tree_opacity", 100) {
                    options.tag_tree.opacity = value as u32;
                }
                options
            }
        }
    };
}

json_fields!(
    smooth_blink,
    block_caret,
    full_line_height_caret,
    smooth_caret_movement,
    method_separators,
    indent_guides,
    highlight_occurrences,
    whitespaces,
    leading_whitespaces,
    inner_whitespaces,
    trailing_whitespaces,
    selection_whitespaces,
    intention_preview,
    editor_font_in_hints
);

pub struct EditorAppearancePage {
    settings: EditorSettings,
    options: EditorAppearanceOptions,
    period: Entity<TextField>,
    easing: Entity<ComboBox>,
    numeration: Entity<ComboBox>,
    levels: Entity<TextField>,
    opacity: Entity<TextField>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl EditorAppearancePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = EditorSettings::get(cx);
        let mut options = cx.try_global::<EditorAppearanceOptions>().cloned().unwrap_or_default();
        options.whitespaces = settings.whitespaces;
        options.indent_guides = settings.indent_guides;
        let period = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&settings.blink_period_ms.to_string(), cx);
            field
        });
        let easing_items = vec![
            message(APPLICATION, "settings.editor.animated.caret.snappy", cx),
            message(APPLICATION, "settings.editor.animated.caret.gliding", cx),
        ];
        let easing = cx.new(|cx| ComboBox::new(easing_items, options.caret_easing, cx));
        let numeration_items = vec![
            message(APPLICATION, "line.numeration.type.absolute", cx),
            message(APPLICATION, "line.numeration.type.relative", cx),
            message(APPLICATION, "line.numeration.type.hybrid", cx),
        ];
        let numeration = cx.new(|cx| ComboBox::new(numeration_items, options.line_numeration, cx));
        let number = |value: f64, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&Spinner::text(value), cx);
                field
            })
        };
        let levels = number(options.tag_tree.levels.into(), cx);
        let opacity = number(f64::from(options.tag_tree.opacity) * 0.01, cx);
        // Until a number is one of those possible, the last one that was counts.
        let subscriptions = vec![
            cx.subscribe(&levels, |this, field, _: &TextFieldEvent, cx| {
                if let Some(levels) = Spinner::value(&field, LEVEL_RANGE.0 as f64, LEVEL_RANGE.1 as f64, cx) {
                    this.options.tag_tree.levels = levels as u32;
                }
                cx.notify();
            }),
            cx.subscribe(&opacity, |this, field, _: &TextFieldEvent, cx| {
                if let Some(opacity) = Spinner::value(&field, 0., 1., cx) {
                    this.options.tag_tree.opacity = (opacity * 100.).round() as u32;
                }
                cx.notify();
            }),
            cx.subscribe(&period, |_, _, _: &TextFieldEvent, cx| cx.notify()),
            cx.subscribe(&easing, |this, combo, _: &ComboBoxEvent, cx| {
                this.options.caret_easing = combo.read(cx).selected();
                cx.notify();
            }),
            cx.subscribe(&numeration, |this, combo, _: &ComboBoxEvent, cx| {
                this.options.line_numeration = combo.read(cx).selected();
                cx.notify();
            }),
        ];
        Self {
            settings,
            options,
            period,
            easing,
            numeration,
            levels,
            opacity,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    /// The page's editor settings, the blinking period from its field when it parses and is in
    /// range (`BLINKING_RANGE`).
    fn editor_settings(&self, cx: &App) -> EditorSettings {
        let current = EditorSettings::get(cx);
        EditorSettings {
            blink_period_ms: int_text_field::value(&self.period, Some(&periods()), cx)
                .map_or(current.blink_period_ms, |period| period as u64),
            ..self.settings.clone()
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let settings = EditorSettings::get(cx);
        self.editor_settings(cx) != settings
            || int_text_field::is_changed(&self.period, settings.blink_period_ms, cx)
            || self.options != cx.try_global::<EditorAppearanceOptions>().cloned().unwrap_or_default()
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.editor_settings(cx);
        self.options.apply_to(&mut settings);
        cx.set_global(settings);
        cx.set_global(self.options.clone());
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn checkbox(
        &self,
        id: &'static str,
        key: &str,
        checked: bool,
        enabled: bool,
        set: fn(&mut Self, bool),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let bundle = match key {
            CODE_LENS => IDE,
            TAG_TREE => XML,
            _ => APPLICATION,
        };
        let text = message(bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = CheckBox::new(id, text.clone(), checked).enabled(enabled).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(page, checked);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

/// `EditorSettingsExternalizable.BLINKING_RANGE`.
fn periods() -> std::ops::RangeInclusive<i32> {
    let (min, max) = BLINK_PERIOD_RANGE;
    min as i32..=max as i32
}

impl Render for EditorAppearancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.settings.clone();
        let o = self.options.clone();
        self.period.update(cx, |field, cx| field.set_enabled(s.blink_caret, cx));
        let period_width = field_width(5, window, cx);
        let easing_width = self.easing.read(cx).preferred_width(window, cx);
        let numeration_width = self.numeration.read(cx).preferred_width(window, cx);
        let spinner_width = Spinner::width(LEVEL_RANGE.1, window, cx);
        let spinner = |spinner: Spinner| vec![Cell::field(spinner.enabled(o.tag_tree.enabled), spinner_width)];
        let rows = vec![
            Row::group(message(IDE, "title.caret", cx)),
            Row::new(vec![
                self.checkbox("blink", "checkbox.caret.blinking.ms", s.blink_caret, true, |p, v| p.settings.blink_caret = v, window, cx)
                    .gap(SMALL_GAP),
                Cell::field(IntTextField::new(self.period.clone(), period_width).range(periods()).keyboard_step(100), period_width),
            ])
            .indent(1),
            Row::new(vec![self.checkbox(
                "smooth-blink",
                "checkbox.smooth.caret.blinking",
                o.smooth_blink,
                s.blink_caret,
                |p, v| p.options.smooth_blink = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "block-caret",
                "checkbox.use.block.caret",
                o.block_caret,
                true,
                |p, v| p.options.block_caret = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "full-height-caret",
                "checkbox.use.full.line.height.caret",
                o.full_line_height_caret,
                true,
                |p, v| p.options.full_line_height_caret = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.checkbox(
                    "smooth-caret",
                    "checkbox.use.animated.caret",
                    o.smooth_caret_movement,
                    true,
                    |p, v| p.options.smooth_caret_movement = v,
                    window,
                    cx,
                ),
                Cell::combo(self.easing.clone(), easing_width).searchable_items(super::appearance::items(&self.easing, cx)),
            ])
            .indent(1),
            Row::group(message(IDE, "title.code.structure", cx)),
            Row::new(vec![self.checkbox(
                "right-margin",
                "checkbox.right.margin",
                s.right_margin,
                true,
                |p, v| p.settings.right_margin = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.checkbox(
                    "line-numbers",
                    "checkbox.show.line.numbers",
                    s.line_numbers,
                    true,
                    |p, v| p.settings.line_numbers = v,
                    window,
                    cx,
                ),
                Cell::combo(self.numeration.clone(), numeration_width).searchable_items(super::appearance::items(&self.numeration, cx)),
            ])
            .indent(1),
            Row::new(vec![self.checkbox(
                "method-separators",
                "checkbox.show.method.separators",
                o.method_separators,
                true,
                |p, v| p.options.method_separators = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "indent-guides",
                "checkbox.show.indent.guides",
                o.indent_guides,
                true,
                |p, v| p.options.indent_guides = v,
                window,
                cx,
            )])
            .indent(1),
            Row::group(message(IDE, "title.presentation", cx)),
            Row::new(vec![self.checkbox(
                "occurrences",
                "checkbox.highlight.selection.occurrences",
                o.highlight_occurrences,
                true,
                |p, v| p.options.highlight_occurrences = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "rounded",
                "checkbox.use.rounded.corners",
                s.rounds_highlighting(cx),
                true,
                |p, v| p.settings.rounded_highlighting = Some(v),
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "hugging",
                "checkbox.end.highlighting.at.text.end",
                o.hugging.unwrap_or_else(|| cx.theme().is_islands()),
                true,
                |p, v| p.options.hugging = Some(v),
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "whitespaces",
                "checkbox.show.whitespaces",
                o.whitespaces,
                true,
                |p, v| p.options.whitespaces = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "leading",
                "checkbox.show.leading.whitespaces",
                o.leading_whitespaces,
                o.whitespaces,
                |p, v| p.options.leading_whitespaces = v,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.checkbox(
                "inner",
                "checkbox.show.inner.whitespaces",
                o.inner_whitespaces,
                o.whitespaces,
                |p, v| p.options.inner_whitespaces = v,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.checkbox(
                "trailing",
                "checkbox.show.trailing.whitespaces",
                o.trailing_whitespaces,
                o.whitespaces,
                |p, v| p.options.trailing_whitespaces = v,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.checkbox(
                "selection-ws",
                "checkbox.show.selection.whitespaces",
                o.selection_whitespaces,
                o.whitespaces,
                |p, v| p.options.selection_whitespaces = v,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.checkbox(
                "editor-font-in-hints",
                "use.editor.font.for.inlays",
                o.editor_font_in_hints,
                true,
                |p, v| p.options.editor_font_in_hints = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "tag-tree",
                TAG_TREE,
                o.tag_tree.enabled,
                true,
                |p, v| p.options.tag_tree.enabled = v,
                window,
                cx,
            )])
            .indent(1),
            Row::labeled(message(XML, LEVELS, cx), spinner(Spinner::new(self.levels.clone(), LEVEL_RANGE.0, LEVEL_RANGE.1)))
                .label_enabled(o.tag_tree.enabled)
                .indent(2),
            Row::labeled(message(XML, OPACITY, cx), spinner(Spinner::decimal(self.opacity.clone(), 0., 1., OPACITY_STEP)))
                .label_enabled(o.tag_tree.enabled)
                .indent(2)
                .bottom_gap(SMALL_ROW_GAP),
            Row::group(message(IDE, "title.code.assistance", cx)),
            Row::new(vec![self.checkbox(
                "intention-bulb",
                "checkbox.show.intention.bulb",
                s.intention_bulb,
                true,
                |p, v| p.settings.intention_bulb = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "intention-preview",
                "checkbox.show.intention.preview",
                o.intention_preview,
                true,
                |p, v| p.options.intention_preview = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox("code-lens", CODE_LENS, s.code_lens, true, |p, v| p.settings.code_lens = v, window, cx)]).indent(1),
        ];
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

/// The texts the page shows, for the settings search (see `appearance::search_hits`).
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    const KEYS: &[&str] = &[
        "checkbox.caret.blinking.ms",
        "checkbox.smooth.caret.blinking",
        "checkbox.use.block.caret",
        "checkbox.use.full.line.height.caret",
        "checkbox.use.animated.caret",
        "checkbox.right.margin",
        "checkbox.show.line.numbers",
        "checkbox.show.method.separators",
        "checkbox.show.indent.guides",
        "checkbox.highlight.selection.occurrences",
        "checkbox.use.rounded.corners",
        "checkbox.end.highlighting.at.text.end",
        "checkbox.show.whitespaces",
        "checkbox.show.leading.whitespaces",
        "checkbox.show.inner.whitespaces",
        "checkbox.show.trailing.whitespaces",
        "checkbox.show.selection.whitespaces",
        "use.editor.font.for.inlays",
        "checkbox.show.intention.bulb",
        "checkbox.show.intention.preview",
        "settings.editor.animated.caret.snappy",
        "settings.editor.animated.caret.gliding",
        "line.numeration.type.absolute",
        "line.numeration.type.relative",
        "line.numeration.type.hybrid",
    ];
    let mut hits: Vec<SharedString> = KEYS.iter().map(|key| message(APPLICATION, key, cx)).collect();
    for key in ["title.caret", "title.code.structure", "title.presentation", "title.code.assistance", CODE_LENS] {
        hits.push(message(IDE, key, cx));
    }
    hits.extend([TAG_TREE, LEVELS, OPACITY].map(|key| message(XML, key, cx)));
    hits
}
