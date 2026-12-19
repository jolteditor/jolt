// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppFontPanel.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppFontOptionsPanel.kt
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppEditorFontOptionsPanel.kt
// - platform/platform-impl/src/com/intellij/application/options/colors/FontPreviewService.kt
// - platform/platform-impl/src/com/intellij/application/options/colors/FontEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontWeightCombo.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontWeightComboUI.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FontFamily.java
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/impl/FontFamilyService.java

//! Editor | Font (`AppEditorFontConfigurable`): the editor font's family, size, line height,
//! letter spacing and ligatures at the left, a preview in the chosen font at the right.

use gpui::{
    AnyElement, App, AppContext as _, BorrowAppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::{BorderedField, context_help, field_width, text_at};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActiveTheme, FontMetrics, Theme};

use crate::form::{Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::message;
use jolt_ui::scrollbar::{self, Scrollbar};

/// `EditorFontsConstants`: the size and line spacing ranges.
const SIZE_RANGE: (f32, f32) = (4., 40.);
const LINE_SPACING_RANGE: (f32, f32) = (0.6, 3.0);
const DEFAULT_LINE_SPACING: f32 = 1.2;
/// `AppFontPanel`: the splitter's proportion and divider.
const PROPORTION: f32 = 0.3;
const DIVIDER: f32 = 7.;
/// The options' vertical scroll bar, always shown, and their insets: 5 at the left of the
/// panel, 5 around the form.
const SCROLL_BAR: f32 = 14.;
/// `FontFamilyCombo`'s width (its 230 pixel renderer and the combo box around it).
const FAMILY_WIDTH: f32 = 302.;
const FAMILY_MIN_WIDTH: f32 = 288.;
/// The Typography Settings combo boxes' shared width (`widthGroup`), the fallback font
/// combo's.
const TYPOGRAPHY_WIDTH: f32 = 286.;
const APPLICATION: &str = "messages.ApplicationBundle";
/// The preview's hint row (`FontEditorPreview`): `empty(10, 15, 10, 0)` around 11 pixel text.
const HINT_HEIGHT: f32 = 34.;

/// `FontPreviewService.fontPreviewText`, its product name Jolt's: each line's parts, bold or not.
const PREVIEW: &[&[(&str, bool)]] = &[
    &[("Jolt is an ", false), ("Integrated", true)],
    &[("Development Environment (IDE)", true), (" designed", false)],
    &[("to maximize productivity. It provides", false)],
    &[("clever code completion, static code", true)],
    &[("analysis, and refactorings,", true), (" and lets", false)],
    &[("you focus on the bright side of", false)],
    &[("software development making", false)],
    &[("it an enjoyable experience.", false)],
    &[],
    &[("Default:", false)],
    &[("abcdefghijklmnopqrstuvwxyz", false)],
    &[("ABCDEFGHIJKLMNOPQRSTUVWXYZ", false)],
    &[("0123456789 (){}[]", false)],
    &[("+ - * / = .,;:!? #&$%@|^", false)],
    &[],
    &[("Bold:", true)],
    &[("abcdefghijklmnopqrstuvwxyz", true)],
    &[("ABCDEFGHIJKLMNOPQRSTUVWXYZ", true)],
    &[("0123456789 (){}[]", true)],
    &[("+ - * / = .,;:!? #&$%@|^", true)],
    &[],
    &[("<!-- -- != := === >= >- >=> |-> -> <$>", false)],
    &[("</> #[ |||> |= ~@", false)],
];

/// The applied values, from the theme.
#[derive(Clone, PartialEq)]
struct FontOptions {
    family: SharedString,
    size: f32,
    line_spacing: f32,
    ligatures: bool,
    weight: u16,
    bold_weight: u16,
    fallback: Option<SharedString>,
    features: Vec<String>,
}

impl FontOptions {
    fn current(theme: &Theme) -> Self {
        Self {
            family: theme.editor_font_family.clone(),
            size: f32::from(theme.editor_font_size),
            line_spacing: theme.editor_line_spacing.or_else(|| theme.editor_scheme().line_spacing()).unwrap_or(DEFAULT_LINE_SPACING),
            ligatures: theme.editor_ligatures,
            weight: theme.editor_weight.0 as u16,
            bold_weight: theme.editor_bold_weight.0 as u16,
            fallback: theme.editor_fallback.clone(),
            features: sorted(theme.editor_features.clone()),
        }
    }
}

fn sorted(mut features: Vec<String>) -> Vec<String> {
    features.sort_by_key(|tag| feature_sort_key(tag));
    features
}

/// `FontFamily`'s recommended subfamilies: the base subfamily nearest to the main weight 400,
/// and for each base subfamily the one nearest to 300 heavier among those after it.
const PREFERRED_MAIN_WEIGHT: i32 = 400;
const PREFERRED_BOLD_WEIGHT_DIFF: i32 = 300;

/// An element placed absolutely at `bounds`.
fn placed(element: AnyElement, bounds: gpui::Bounds<f32>) -> gpui::Div {
    div().absolute().left(px(bounds.origin.x)).top(px(bounds.origin.y)).w(px(bounds.size.width)).h(px(bounds.size.height)).child(element)
}

/// A family's base subfamilies (`FontFamilyService.getSubFamilies`): the bundled family's
/// weights, or else Regular and Bold, as for a runtime without the fonts' weights.
fn subfamilies(family: &str) -> Vec<(&'static str, u16)> {
    let bundled = jolt_ui::fonts::bundled_subfamilies(family);
    if bundled.is_empty() { vec![("Regular", 400), ("Bold", 700)] } else { bundled }
}

/// The selected subfamily of a weight: the one of that weight, or else the recommended one.
fn weight_index(subfamilies: &[(&'static str, u16)], weight: u16, bold: bool) -> usize {
    subfamilies
        .iter()
        .position(|(_, w)| *w == weight)
        .or_else(|| {
            let regular = recommended_regular(subfamilies)?;
            if bold { recommended_bold(subfamilies, regular) } else { Some(regular) }
        })
        .unwrap_or(0)
}

/// A family's OpenType features with their labels, in the panel's order.
fn features(family: &str, cx: &mut App) -> Vec<(String, SharedString)> {
    let mut features: Vec<(String, SharedString)> =
        jolt_ui::fonts::bundled_features(family).into_iter().filter_map(|tag| feature_label(&tag, cx).map(|label| (tag, label))).collect();
    features.sort_by_key(|(tag, _)| feature_sort_key(tag));
    features
}

fn nearest(subfamilies: &[(&'static str, u16)], from: usize, weight: i32) -> Option<usize> {
    (from..subfamilies.len()).min_by_key(|&index| (i32::from(subfamilies[index].1) - weight).abs())
}

fn recommended_regular(subfamilies: &[(&'static str, u16)]) -> Option<usize> {
    nearest(subfamilies, 0, PREFERRED_MAIN_WEIGHT)
}

fn recommended_bold(subfamilies: &[(&'static str, u16)], main: usize) -> Option<usize> {
    let weight = i32::from(subfamilies.get(main)?.1) + PREFERRED_BOLD_WEIGHT_DIFF;
    nearest(subfamilies, main + 1, weight).or(Some(main))
}

/// `AppFontOptionsPanel.getFeatureLabel`'s keys, and its order (`getFeatureSortingKey`):
/// stylistic sets, the slashed zero, the named features, then character variants.
fn feature_label(tag: &str, cx: &mut App) -> Option<SharedString> {
    let named = ["case", "clig", "dlig", "hlig", "onum", "salt", "zero"];
    if named.contains(&tag) {
        return Some(message(APPLICATION, &format!("settings.editor.font.feature.{tag}"), cx));
    }
    let number = tag.get(2..).filter(|_| tag.len() == 4).and_then(|n| n.parse::<u32>().ok())?;
    let key = match &tag[..2] {
        "ss" => "settings.editor.font.feature.ss",
        "cv" => "settings.editor.font.feature.cv",
        _ => return None,
    };
    Some(message(APPLICATION, key, cx).replace("{0}", &number.to_string()).into())
}

fn feature_sort_key(tag: &str) -> String {
    let numbered = |prefix: &str| tag.len() == 4 && tag.starts_with(prefix) && tag[2..].parse::<u32>().is_ok();
    if numbered("ss") {
        format!("0-{tag}")
    } else if numbered("cv") {
        format!("Z-{tag}")
    } else {
        match tag {
            "zero" => "1".into(),
            "case" | "clig" | "dlig" | "hlig" | "onum" | "salt" => format!("2-{tag}"),
            _ => format!("X-{tag}"),
        }
    }
}

pub struct FontPage {
    families: Vec<SharedString>,
    family: Entity<ComboBox>,
    size: Entity<TextField>,
    line_spacing: Entity<TextField>,
    letter_spacing: Entity<TextField>,
    ligatures: bool,
    /// The Typography Settings group, collapsed at first.
    typography: bool,
    subfamilies: Vec<(&'static str, u16)>,
    main_weight: Entity<ComboBox>,
    bold_weight: Entity<ComboBox>,
    fallbacks: Vec<SharedString>,
    fallback: Entity<ComboBox>,
    /// The font's features with their labels, in IntelliJ's order, and those turned on.
    features: Vec<(String, SharedString)>,
    enabled_features: Vec<String>,
    /// The options' scroll pane (`VERTICAL_SCROLLBAR_ALWAYS`) and its bar.
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    _subscriptions: Vec<Subscription>,
}

impl FontPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let options = FontOptions::current(cx.theme());
        let families = monospaced_families(&options.family, cx);
        let selected = families.iter().position(|family| *family == options.family).unwrap_or(0);
        let family = cx.new(|cx| {
            let mut combo = ComboBox::new(families.clone(), selected, cx);
            combo.set_width(FAMILY_WIDTH);
            combo
        });
        let field = |text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&text, cx);
                field
            })
        };
        let size = field(format!("{:.1}", options.size), cx);
        let line_spacing = field(format!("{}", options.line_spacing), cx);
        let letter_spacing = field("0.00".into(), cx);
        // Typography: the family's weights, its fallback font and its features.
        let subfamilies = subfamilies(&options.family);
        let names: Vec<SharedString> = subfamilies.iter().map(|(name, _)| SharedString::from(*name)).collect();
        let main_weight = cx.new(|cx| {
            let mut combo = ComboBox::new(names.clone(), weight_index(&subfamilies, options.weight, false), cx);
            combo.set_width(TYPOGRAPHY_WIDTH);
            combo
        });
        let bold_weight = cx.new(|cx| {
            let mut combo = ComboBox::new(names.clone(), weight_index(&subfamilies, options.bold_weight, true), cx);
            combo.set_width(TYPOGRAPHY_WIDTH);
            combo
        });
        let mut fallbacks = vec![SharedString::from("<None>")];
        let mut all: Vec<String> = cx.text_system().all_font_names();
        all.sort_by_key(|name| name.to_lowercase());
        all.dedup();
        fallbacks.extend(all.into_iter().filter(|name| !name.starts_with('.')).map(SharedString::from));
        let fallback_index = options.fallback.as_ref().and_then(|f| fallbacks.iter().position(|item| item == f)).unwrap_or(0);
        let fallback = cx.new(|cx| {
            let mut combo = ComboBox::new(fallbacks.clone(), fallback_index, cx);
            combo.set_width(TYPOGRAPHY_WIDTH);
            combo
        });
        let features = features(&options.family, cx);
        let subscriptions = vec![
            cx.subscribe(&family, |this, _, _: &ComboBoxEvent, cx| this.family_changed(cx)),
            cx.subscribe(&size, |_, _, _: &TextFieldEvent, cx| cx.notify()),
            cx.subscribe(&line_spacing, |_, _, _: &TextFieldEvent, cx| cx.notify()),
            cx.subscribe(&main_weight, |this, _, _: &ComboBoxEvent, cx| {
                // A new main weight takes its recommended bold weight (`boldSubFamily = null`).
                let main = this.main_weight.read(cx).selected();
                if let Some(bold) = recommended_bold(&this.subfamilies, main) {
                    this.bold_weight.update(cx, |combo, cx| combo.set_selected(bold, cx));
                }
                this.update_recommended(cx);
                cx.notify();
            }),
            cx.subscribe(&bold_weight, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
            cx.subscribe(&fallback, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
        ];
        let scroll = ScrollHandle::new();
        let scrollbar = scrollbar::for_handle(&scroll, cx);
        let mut page = Self {
            scroll,
            scrollbar,
            families,
            family,
            size,
            line_spacing,
            letter_spacing,
            ligatures: options.ligatures,
            typography: false,
            subfamilies,
            main_weight,
            bold_weight,
            fallbacks,
            fallback,
            features,
            enabled_features: options.features.clone(),
            _subscriptions: subscriptions,
        };
        page.update_recommended(cx);
        page
    }

    /// Another family: its weights, keeping the chosen ones where it has them, and its features
    /// (`AppFontOptionsPanel.updateFontPreferences`).
    fn family_changed(&mut self, cx: &mut Context<Self>) {
        let Some(family) = self.families.get(self.family.read(cx).selected()).cloned() else { return };
        let weight = |combo: &Entity<ComboBox>, cx: &App| self.subfamilies.get(combo.read(cx).selected()).map(|(_, w)| *w);
        let (main, bold) = (weight(&self.main_weight, cx).unwrap_or(400), weight(&self.bold_weight, cx).unwrap_or(700));
        self.subfamilies = subfamilies(&family);
        let names: Vec<SharedString> = self.subfamilies.iter().map(|(name, _)| SharedString::from(*name)).collect();
        let (main, bold) = (weight_index(&self.subfamilies, main, false), weight_index(&self.subfamilies, bold, true));
        self.main_weight.update(cx, |combo, cx| combo.set_items(names.clone(), main, cx));
        self.bold_weight.update(cx, |combo, cx| combo.set_items(names, bold, cx));
        self.features = features(&family, cx);
        self.update_recommended(cx);
        cx.notify();
    }

    /// The bold combo marks the recommended bold of the main weight (`FontWeightCombo(true)`).
    fn update_recommended(&mut self, cx: &mut Context<Self>) {
        let main = self.main_weight.read(cx).selected();
        let recommended = recommended_bold(&self.subfamilies, main);
        let label = message(APPLICATION, "settings.editor.font.recommended", cx);
        let secondary = (0..self.subfamilies.len()).map(|index| (Some(index) == recommended).then(|| label.clone())).collect();
        self.bold_weight.update(cx, |combo, cx| combo.set_secondary(secondary, cx));
    }

    /// The values on the page; a value that does not parse, or is out of range, keeps the
    /// applied one (`AbstractFontOptionsPanel` restores the field).
    fn options(&self, cx: &App) -> FontOptions {
        let current = FontOptions::current(cx.theme());
        let parse = |field: &Entity<TextField>, (min, max): (f32, f32), fallback: f32| {
            field.read(cx).text().trim().parse::<f32>().ok().filter(|value| (min..=max).contains(value)).unwrap_or(fallback)
        };
        FontOptions {
            family: self.families.get(self.family.read(cx).selected()).cloned().unwrap_or(current.family),
            size: parse(&self.size, SIZE_RANGE, current.size),
            line_spacing: parse(&self.line_spacing, LINE_SPACING_RANGE, current.line_spacing),
            ligatures: self.ligatures,
            weight: self.subfamilies.get(self.main_weight.read(cx).selected()).map_or(current.weight, |(_, w)| *w),
            bold_weight: self.subfamilies.get(self.bold_weight.read(cx).selected()).map_or(current.bold_weight, |(_, w)| *w),
            fallback: match self.fallback.read(cx).selected() {
                0 => None,
                index => self.fallbacks.get(index).cloned(),
            },
            features: sorted(self.enabled_features.clone()),
        }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.options(cx) != FontOptions::current(cx.theme())
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let options = self.options(cx);
        cx.update_global::<Theme, _>(|theme, _| {
            theme.editor_font_family = options.family.clone();
            theme.editor_font_size = px(options.size);
            theme.editor_line_spacing = Some(options.line_spacing);
            theme.editor_ligatures = options.ligatures;
            theme.editor_weight = gpui::FontWeight(f32::from(options.weight));
            theme.editor_bold_weight = gpui::FontWeight(f32::from(options.bold_weight));
            theme.editor_fallback = options.fallback.clone();
            theme.editor_features = options.features.clone();
        });
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let typography = self.typography;
        let scroll = self.scroll.clone();
        let scrollbar = self.scrollbar.clone();
        *self = Self::new(cx);
        self.typography = typography;
        self.scroll = scroll;
        self.scrollbar = scrollbar;
        cx.notify();
    }

    /// The options form (`AppFontOptionsPanel`).
    fn form(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, f32, f32) {
        let size_width = field_width(4, window, cx);
        let letter_width = field_width(6, window, cx);
        let ligatures_label = "Enable ligatures";
        let checkbox_width = CheckBox::width(ligatures_label, window, cx);
        let page = cx.weak_entity();
        let ligatures = CheckBox::new("ligatures", ligatures_label, self.ligatures).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                page.ligatures = checked;
                cx.notify();
            })
            .ok();
        });
        let rows = vec![
            Row::labeled("Font:", vec![Cell::field(self.family.clone(), FAMILY_WIDTH).searchable_items(self.families.clone())]),
            Row::labeled(
                "Size:",
                vec![
                    Cell::field(BorderedField::new(self.size.clone(), size_width), size_width),
                    Cell::label("Line height:", window, cx),
                    Cell::field(BorderedField::new(self.line_spacing.clone(), size_width), size_width),
                ],
            ),
            Row::labeled(
                "Letter spacing:",
                vec![
                    Cell::field(jolt_ui::unported::wrap(BorderedField::new(self.letter_spacing.clone(), letter_width), true), letter_width)
                        .gap(SMALL_GAP),
                    Cell::icon(context_help()),
                ],
            )
            .bottom_gap(SMALL_ROW_GAP),
            Row::new(vec![
                Cell::checkbox(ligatures, checkbox_width).gap(SMALL_GAP).searchable(ligatures_label),
                Cell::icon(context_help()),
            ])
            .bottom_gap(SMALL_ROW_GAP),
        ];
        layout(rows, None, window, cx)
    }
}

/// The installed monospaced families, the current one first if it is not among them
/// (`FontFamilyCombo` lists them under "Monospaced").
fn monospaced_families(current: &SharedString, cx: &App) -> Vec<SharedString> {
    let text_system = cx.text_system();
    let mut names: Vec<String> = text_system.all_font_names();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    let mut families: Vec<SharedString> = names
        .into_iter()
        .filter(|name| !name.starts_with('.'))
        .filter(|name| {
            let id = text_system.resolve_font(&gpui::font(name.clone()));
            let advance = |ch| text_system.advance(id, px(13.), ch).map(|size| f32::from(size.width)).ok();
            matches!((advance('i'), advance('W')), (Some(i), Some(w)) if i > 0. && (i - w).abs() < 0.01)
        })
        .map(SharedString::from)
        .collect();
    if !families.contains(current) {
        families.insert(0, current.clone());
    }
    families
}

impl FontPage {
    /// The expanded Typography Settings (`collapsibleGroup`): the weights and the fallback font
    /// sharing a label column, their comments under the combo boxes, then the character variants
    /// (`buttonsGroup`) as check boxes.
    fn typography(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, f32) {
        let main = message(APPLICATION, "settings.editor.font.main.weight", cx);
        let bold = message(APPLICATION, "settings.editor.font.bold.weight", cx);
        let fallback = message(APPLICATION, "secondary.font", cx);
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let weights: Vec<SharedString> = self.subfamilies.iter().map(|(name, _)| SharedString::from(*name)).collect();
        let label_column = [&main, &bold, &fallback]
            .iter()
            .map(|label| f32::from(jolt_ui::text_metrics::java_string_width(label, &font, theme.ui_font_size, window)))
            .fold(0., f32::max)
            + SMALL_GAP;
        let rows = vec![
            Row::labeled(main, vec![Cell::combo(self.main_weight.clone(), TYPOGRAPHY_WIDTH).searchable_items(weights.clone())]),
            Row::labeled(bold, vec![Cell::combo(self.bold_weight.clone(), TYPOGRAPHY_WIDTH).searchable_items(weights)])
                .bottom_gap(SMALL_ROW_GAP),
            Row::comment_at(message(APPLICATION, "settings.editor.font.bold.weight.hint", cx), label_column),
            Row::labeled(fallback, vec![Cell::field(self.fallback.clone(), TYPOGRAPHY_WIDTH).searchable_items(self.fallbacks.clone())]),
            Row::comment_at(message(APPLICATION, "label.fallback.fonts.list.description", cx), label_column),
        ];
        let (form, _, mut height) = layout(rows, None, window, cx);
        let mut group = div().relative().child(form);
        if !self.features.is_empty() {
            // The variants' title, then their check boxes indented under it.
            let title = Cell::label(message(APPLICATION, "settings.editor.font.character.variants", cx), window, cx);
            let title_top = height + 4.;
            group = group.child(div().absolute().left_0().top(px(title_top)).child(title.element));
            let mut y = title_top + title.height + 2. + 2.;
            for (index, (tag, label)) in self.features.iter().enumerate() {
                let checked = self.enabled_features.contains(tag);
                let page = cx.weak_entity();
                let tag = tag.clone();
                let check = CheckBox::new(("variant", index), label.clone(), checked).on_toggle(move |checked, _, cx| {
                    let tag = tag.clone();
                    page.update(cx, |page, cx| {
                        page.enabled_features.retain(|feature| *feature != tag);
                        if checked {
                            page.enabled_features.push(tag);
                        }
                        cx.notify();
                    })
                    .ok();
                });
                let x = crate::form::INDENT - 4.;
                let width = CheckBox::width(label, window, cx);
                let bounds = gpui::Bounds::new(gpui::point(x, y), gpui::size(width, jolt_ui::checkbox::HEIGHT));
                let (top, left, bottom, right) = jolt_ui::checkbox::INSETS;
                let insets = crate::form::Padding { top, left, bottom, right };
                if let Some((hole, area)) = crate::spotlight::hole(std::slice::from_ref(label), bounds, insets, cx) {
                    group = group.child(placed(hole, area));
                }
                group = group.child(div().absolute().left(px(x)).top(px(y)).child(check));
                y += 29.;
            }
            height = y - 2.;
        }
        (group.h(px(height)).into_any_element(), height)
    }
}

impl Render for FontPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.options(cx);
        let (form, form_width, form_height) = self.form(window, cx);
        let typography = self.typography.then(|| self.typography(window, cx));
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        // The splitter honors the options' minimum: their form with the family combo at its
        // minimum width, the insets and the scroll bar.
        let options_width = 5. + 5. + form_width - (FAMILY_WIDTH - FAMILY_MIN_WIDTH) + 5. + SCROLL_BAR;
        // In the options' panel (5 pixels in): the form inside a 5 pixel border; the panel under
        // it after the last row's small gap, its comment 6 pixels down; then, 20 pixels down,
        // the collapsible "Typography Settings" (`CollapsibleTitledSeparatorImpl`): a chevron,
        // the title and a line to the right edge.
        let comment_top = 5. + form_height + SMALL_ROW_GAP + 6.;
        let (comment, _) = crate::form::comment("See line height and ligatures also in <a>Reader mode</a>", cx);
        let group_top = comment_top - 6. + 56. + 20. - 1.;
        let separator_color = theme.color_or("Group.separatorColor", 0x33353B);
        let label_color = theme.color_or("Label.foreground", 0xD1D3D9);
        let ui_metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let title = message(APPLICATION, "settings.editor.font.typography.settings", cx);
        let title_text = title.clone();
        let theme = cx.theme();
        let title_width = f32::from(jolt_ui::text_metrics::java_string_width(
            &title,
            &jolt_ui::fonts::ui_font(&theme.ui_font_family),
            theme.ui_font_size,
            window,
        ));
        let chevron = if self.typography { "expui/general/chevronDown.svg" } else { "expui/general/chevronRight.svg" };
        let group_width = options_width - 5. - 2. - SCROLL_BAR - 5.;
        let mut content_height = group_top + 29. + 5.;
        let bar_room = if scrollbar::style(cx) == scrollbar::Style::Legacy { SCROLL_BAR } else { 0. };
        let mut options_content = div()
            .relative()
            .w(px(options_width - 5. - SCROLL_BAR))
            .child(div().absolute().left(px(5.)).top(px(5.)).w(px(form_width)).h(px(form_height)).child(form))
            .child(div().absolute().left(px(5.)).top(px(comment_top)).child(comment))
            .child(
                div()
                    .id("typography")
                    .absolute()
                    .left(px(2.))
                    .top(px(group_top))
                    .w(px(group_width))
                    .h(px(29.))
                    .cursor_pointer()
                    .child(div().absolute().left(px(3.)).top(px(7.)).child(jolt_ui::icon(chevron)))
                    .child(text_at(title, 23., 7 + ui_metrics.ascent, theme.ui_font_size, label_color, cx))
                    .child(
                        div()
                            .absolute()
                            .left(px(3. + 16. + 4. + title_width + 6. + 3.))
                            .right_0()
                            .top(px(16.))
                            .h(px(1.))
                            .bg(separator_color),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.typography = !this.typography;
                        cx.notify();
                    })),
            );
        // The title's label (`CollapsibleTitledSeparatorImpl.createLabel`): the chevron and the
        // text inside insets of (7, 3, 5, 6).
        let title_bounds = gpui::Bounds::new(gpui::point(2., group_top), gpui::size(3. + 16. + 4. + title_width + 6., 29.));
        let title_insets = crate::form::Padding { top: 7., left: 3., bottom: 5., right: 6. };
        if let Some((hole, area)) = crate::spotlight::hole(std::slice::from_ref(&title_text), title_bounds, title_insets, cx) {
            options_content = options_content.child(placed(hole, area));
        }
        if let Some((group, height)) = typography {
            let top = group_top + 30.;
            options_content = options_content.child(div().absolute().left(px(5. + crate::form::INDENT)).top(px(top)).child(group));
            content_height = top + height + 5.;
        }

        div()
            .relative()
            .size_full()
            // `AppFontPanel`: a line above the splitter.
            .child(div().absolute().left_0().right_0().top_0().h(px(1.)).bg(border))
            // The options' scroll pane, 5 pixels in. Its bar shows always, so an opaque one keeps
            // its room beside the viewport.
            .child(
                div().absolute().left(px(5.)).top(px(1.)).bottom_0().w(px(options_width - 5.)).child(
                    scrollbar::vertical_pane(
                        div()
                            .id("font-options")
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(options_width - 5. - bar_room))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(options_content.h(px(content_height))),
                        &self.scroll,
                        &self.scrollbar,
                        cx,
                    )
                    .size_full(),
                ),
            )
            .child(self.preview(&options, options_width.max(PROPORTION * 600.), cx))
    }
}

impl FontPage {
    /// The preview (`FontEditorPreview`): the sample text in the page's font, without a gutter,
    /// between one pixel lines, above its hint.
    fn preview(&self, options: &FontOptions, left: f32, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let background = jolt_ui::current_theme::editor::background(theme);
        let text = jolt_ui::current_theme::editor::foreground(theme);
        let size = px(options.size);
        // The editor's line metrics (`EditorView.measureMetrics`), as the preview is an editor.
        let editor_metrics = jolt_editor::metrics::EditorMetrics::new(&options.family, size, options.line_spacing, cx);
        let metrics = editor_metrics.font;
        let line_height = editor_metrics.line_height as f32;
        let baseline = editor_metrics.ascent;
        let font = jolt_ui::styled_editor_font(
            &options.family,
            options.ligatures,
            FontWeight(f32::from(options.weight)),
            &options.features,
            options.fallback.as_ref(),
        );
        let bold = FontWeight(f32::from(options.bold_weight));
        let lines = PREVIEW.iter().enumerate().map(|(index, parts)| {
            div()
                .absolute()
                .left(px(11.))
                .top(px(index as f32 * line_height) + metrics.top_for_baseline(baseline))
                .h(metrics.line_height())
                .line_height(metrics.line_height())
                .flex()
                .font(font.clone())
                .text_size(size)
                .text_color(text)
                .whitespace_nowrap()
                .children(parts.iter().map(|(part, is_bold)| div().when(*is_bold, |part| part.font_weight(bold)).child(*part)))
        });
        let hint_color = theme.color_or("Label.infoForeground", 0x73767C);
        let hint_size = theme.ui_font_size - px(2.);
        let hint_metrics = FontMetrics::new(&theme.ui_font_family, hint_size, FontWeight::NORMAL, cx);
        div()
            .absolute()
            .left(px(left + DIVIDER))
            .right_0()
            .top(px(1.))
            .bottom_0()
            .border_l_1()
            .border_r_1()
            .border_color(border)
            .child(div().absolute().left_0().right_0().top_0().bottom(px(HINT_HEIGHT)).overflow_hidden().bg(background).children(lines))
            .child(div().absolute().left_0().right_0().bottom_0().h(px(HINT_HEIGHT)).child(text_at(
                "Enter any text to preview",
                15.,
                hint_metrics.string_y(HINT_HEIGHT as i32),
                hint_size,
                hint_color,
                cx,
            )))
    }
}

/// The texts the page shows, for the settings search (see `appearance::search_hits`); the font
/// families are left out.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<SharedString> =
        ["Font:", "Size:", "Line height:", "Letter spacing:", "Enable ligatures"].map(SharedString::from).to_vec();
    for key in [
        "settings.editor.font.typography.settings",
        "settings.editor.font.main.weight",
        "settings.editor.font.bold.weight",
        "secondary.font",
        "settings.editor.font.character.variants",
    ] {
        hits.push(message(APPLICATION, key, cx));
    }
    let family = cx.theme().editor_font_family.clone();
    hits.extend(subfamilies(&family).into_iter().map(|(name, _)| SharedString::from(name)));
    hits.extend(features(&family, cx).into_iter().map(|(_, label)| label));
    hits
}
