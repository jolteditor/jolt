// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppFontPanel.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppFontOptionsPanel.kt
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/AppEditorFontOptionsPanel.kt
// - platform/platform-impl/src/com/intellij/application/options/colors/AbstractFontOptionsPanel.java
// - platform/platform-impl/src/com/intellij/application/options/colors/FontPreviewService.kt
// - platform/platform-impl/src/com/intellij/application/options/colors/FontEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontDiffPopup.kt
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontWeightCombo.java
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontWeightComboUI.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FontFamily.java
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/impl/FontFamilyService.java

//! Editor | Font (`AppEditorFontConfigurable`): the editor font's family, size, line height,
//! letter spacing and ligatures at the left, a text to try them on at the right.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, BorrowAppContext as _, Context, Entity, EventEmitter, Focusable as _, Font, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, Modifiers, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window, div, px,
};
use jolt_editor::metrics::{LETTER_SPACING_RANGE, LINE_SPACING_RANGE, Spacing};
use jolt_editor::{Editor, EditorEvent, EditorFont};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::{BorderedField, Outline, context_help, context_help_for, field_width, text_at};
use jolt_ui::form_layout::COMPONENT_GAP;
use jolt_ui::help_tooltip::{HelpTooltip, PopupPanel};
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem, present};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::{glyphs, java_string_width};
use jolt_ui::titled_separator::CollapsibleSeparator;
use jolt_ui::{ActiveTheme, FontMetrics, PerformAction, Theme};

use crate::font_families::{self, FontList};
use crate::form::{Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::pages::GoToPage;
use crate::pages::color_scheme::GoToOption;
use crate::storage::AppProperties;
use crate::text::{message, text};
use jolt_ui::scrollbar::{self, Scrollbar};

/// `EditorFontsConstants`: the size's range.
const SIZE_RANGE: (f32, f32) = (4., 40.);
/// `getDefaultEditorFontSize` and `getDefaultEditorLineSpacing`, for a field with no number.
const DEFAULT_SIZE: f32 = 12.;
const DEFAULT_LINE_SPACING: f32 = 1.;
/// `AppFontPanel`: the splitter's proportion and divider.
const PROPORTION: f32 = 0.3;
const DIVIDER: f32 = 7.;
/// The options' vertical scroll bar, always shown, and their insets: 5 at the left of the
/// panel, 5 around the form.
const SCROLL_BAR: f32 = 14.;
/// `UIUtil.PANEL_REGULAR_INSETS`: at the top and bottom, and at the sides.
const PANEL_INSETS: (f32, f32) = (8., 12.);
const GENERAL_COLORS: &str = "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.GeneralColorsPage";
/// The option that shows the weight of bold text, on the color scheme's General page.
const DEFAULT_TEXT: GoToOption = GoToOption { page: GENERAL_COLORS, path: "Text//Default text" };
/// `FontPreferences.DEFAULT_FONT_NAME`.
const DEFAULT_FAMILY: &str = "JetBrains Mono";
const APPLICATION: &str = "messages.ApplicationBundle";
/// The preview's hint row (`FontEditorPreview`): `empty(10, 15, 10, 0)` around 11 pixel text.
const HINT_HEIGHT: f32 = 34.;

/// The property with the preview's own text (`FontEditorPreview`).
const PREVIEW_TEXT_KEY: &str = "FontPreviewText";
const RESTORE_TEXT: &str = "RestoreFontPreviewTextAction";
const TOGGLE_BOLD: &str = "fontEditorPreview.ToggleBoldFont";

/// `FontPreviewService.fontPreviewText`, its product name Jolt's.
const PREVIEW: &str = "\
Jolt is an <bold>Integrated\u{20}
Development Environment (IDE)</bold> designed
to maximize productivity. It provides
<bold>clever code completion, static code
analysis, and refactorings,</bold> and lets
you focus on the bright side of
software development making
it an enjoyable experience.

Default:
abcdefghijklmnopqrstuvwxyz
ABCDEFGHIJKLMNOPQRSTUVWXYZ
0123456789 (){}[]
+ - * / = .,;:!? #&$%@|^

<bold>Bold:
abcdefghijklmnopqrstuvwxyz
ABCDEFGHIJKLMNOPQRSTUVWXYZ
0123456789 (){}[]
+ - * / = .,;:!? #&$%@|^</bold>

<!-- -- != := === >= >- >=> |-> -> <$>
</> #[ |||> |= ~@

";

/// The applied values, from the theme.
#[derive(Clone, PartialEq)]
struct FontOptions {
    family: SharedString,
    size: f32,
    spacing: Spacing,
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
            spacing: Spacing::of(theme),
            ligatures: theme.editor_ligatures,
            weight: theme.editor_weight.0 as u16,
            bold_weight: theme.editor_bold_weight.0 as u16,
            fallback: theme.editor_fallback.clone(),
            features: sorted(theme.editor_features.clone()),
        }
    }
}

impl FontOptions {
    /// `AppEditorFontOptions.initDefaults`: `FontPreferences`' defaults, in the family's recommended weights.
    fn defaults() -> Self {
        let family = SharedString::from(DEFAULT_FAMILY);
        let subfamilies = subfamilies(&family);
        let main = recommended_regular(&subfamilies).unwrap_or(0);
        let weight = |index: usize| subfamilies.get(index).map_or(400, |(_, weight)| *weight);
        Self {
            size: 13.,
            spacing: Spacing { line: 1.2, letter: 0. },
            ligatures: false,
            weight: weight(main),
            bold_weight: weight(recommended_bold(&subfamilies, main).unwrap_or(main)),
            fallback: None,
            features: Vec::new(),
            family,
        }
    }

    fn editor_font(&self) -> EditorFont {
        let weight = FontWeight(f32::from(self.weight));
        EditorFont {
            font: jolt_ui::styled_editor_font(&self.family, self.ligatures, weight, &self.features, self.fallback.as_ref()),
            bold_weight: FontWeight(f32::from(self.bold_weight)),
            size: px(self.size),
            spacing: self.spacing,
        }
    }
}

/// `Float.parseFloat`, which takes white space around the number.
fn number(field: &Entity<TextField>, cx: &App) -> Option<f32> {
    field.read(cx).text().trim().parse().ok().filter(|number: &f32| !number.is_nan())
}

/// `formatLetterSpacing`: two decimals, or three.
fn letter_spacing_text(spacing: f32) -> String {
    let text = format!("{:.3}", spacing + 0.);
    text.strip_suffix('0').map(str::to_owned).unwrap_or(text)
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
    /// The last letter spacing that its field had a valid text for.
    letters: f32,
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
    /// The family that these are for, and those each family had turned on when it was left (`recentFeatures`).
    features_of: SharedString,
    recent_features: HashMap<SharedString, Vec<String>>,
    /// The options' scroll pane (`VERTICAL_SCROLLBAR_ALWAYS`) and its bar.
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// The preview's editor, from the first frame on, and the font it was last given.
    preview: Option<Entity<Editor>>,
    previewed: Option<EditorFont>,
    menu: ContextMenu,
    _preview: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl FontPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_options(&FontOptions::current(cx.theme()), cx)
    }

    fn with_options(options: &FontOptions, cx: &mut Context<Self>) -> Self {
        let families = font_families::names(FontList::Editor, Some(&options.family), false, cx);
        let selected = families.iter().position(|family| *family == options.family).unwrap_or(0);
        let family = cx.new(|cx| {
            let mut combo = ComboBox::new(families.clone(), selected, cx);
            // The size it has when the page is laid out, as the families are still being collected.
            let item_width = font_families::ITEM_WIDTH + font_families::PROGRESS_ICON;
            font_families::set_up_family_combo(&mut combo, &families, item_width, cx);
            combo
        });
        let field = |text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&text, cx);
                field.claim_keys(&["up", "down"]);
                field
            })
        };
        let size = field(format!("{:?}", options.size), cx);
        let line_spacing = field(format!("{:?}", options.spacing.line), cx);
        let letter_spacing = field(letter_spacing_text(options.spacing.letter), cx);
        // Typography: the family's weights, its fallback font and its features.
        let subfamilies = subfamilies(&options.family);
        let names: Vec<SharedString> = subfamilies.iter().map(|(name, _)| SharedString::from(*name)).collect();
        let main_weight = cx.new(|cx| {
            let mut combo = ComboBox::new(names.clone(), weight_index(&subfamilies, options.weight, false), cx);
            combo.set_list_popup();
            combo
        });
        let bold_weight = cx.new(|cx| {
            let mut combo = ComboBox::new(names.clone(), weight_index(&subfamilies, options.bold_weight, true), cx);
            combo.set_list_popup();
            combo
        });
        let mut fallbacks = vec![SharedString::from("<None>")];
        fallbacks.extend(font_families::names(FontList::Editor, None, true, cx));
        let fallback_index = options.fallback.as_ref().and_then(|f| fallbacks.iter().position(|item| item == f)).unwrap_or(0);
        let fallback = cx.new(|cx| {
            let mut combo = ComboBox::new(fallbacks.clone(), fallback_index, cx);
            font_families::set_up_family_combo(&mut combo, &fallbacks, font_families::ITEM_WIDTH, cx);
            combo
        });
        let features = features(&options.family, cx);
        let subscriptions = vec![
            cx.subscribe(&family, |this, _, _: &ComboBoxEvent, cx| this.family_changed(cx)),
            cx.subscribe(&size, |_, _, _: &TextFieldEvent, cx| cx.notify()),
            cx.subscribe(&line_spacing, |_, _, _: &TextFieldEvent, cx| cx.notify()),
            cx.subscribe(&letter_spacing, |this, _, _: &TextFieldEvent, cx| {
                this.letters = this.valid_letter_spacing(cx).unwrap_or(this.letters);
                cx.notify();
            }),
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
            letters: options.spacing.letter,
            ligatures: options.ligatures,
            typography: false,
            subfamilies,
            main_weight,
            bold_weight,
            fallbacks,
            fallback,
            features,
            enabled_features: options.features.clone(),
            features_of: options.family.clone(),
            recent_features: HashMap::from([(options.family.clone(), options.features.clone())]),
            preview: None,
            previewed: None,
            menu: ContextMenu::default(),
            _preview: Vec::new(),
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
        // `restoreSelectedVariants`. A family that is new to the page keeps the variants of the last one.
        let shown = |feature: &&String| self.features.iter().any(|(tag, _)| tag == *feature);
        let enabled = self.enabled_features.iter().filter(shown).cloned().collect();
        self.recent_features.insert(std::mem::replace(&mut self.features_of, family.clone()), enabled);
        if let Some(recent) = self.recent_features.get(&family) {
            self.enabled_features = recent.clone();
        }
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

    /// `LetterSpacingEditor.parseValue`.
    fn valid_letter_spacing(&self, cx: &App) -> Option<f32> {
        let (min, max) = LETTER_SPACING_RANGE;
        number(&self.letter_spacing, cx).filter(|value| (min..=max).contains(value))
    }

    /// The Up and Down keys in the number fields (`addArrowKeySteps` and the size field's own listener).
    fn step(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        let up = match event.keystroke.key.as_str() {
            "up" => 1.,
            "down" => -1.,
            _ => return,
        };
        let steps: [(_, _, _, fn(f32) -> String); 3] = [
            (&self.size, 1., SIZE_RANGE, |value| format!("{value:?}")),
            (&self.line_spacing, 0.1, LINE_SPACING_RANGE, |value| format!("{value:.1}")),
            (&self.letter_spacing, 0.01, LETTER_SPACING_RANGE, |value| format!("{value:.2}")),
        ];
        let focused = steps.into_iter().find(|(field, ..)| field.focus_handle(cx).is_focused(window));
        if let Some((field, step, (min, max), text)) = focused
            && let Some(value) = number(field, cx)
        {
            let text = text((value + up * step).clamp(min, max));
            field.clone().update(cx, |field, cx| {
                field.set_text(&text, cx);
                // `JTextField.setText` leaves the caret at the start.
                field.select_range(0, 0, cx);
            });
            cx.stop_propagation();
        }
    }

    /// The values on the page. A size or line height out of its range counts as the nearest in it.
    fn options(&self, cx: &App) -> FontOptions {
        let current = FontOptions::current(cx.theme());
        let parse = |field: &Entity<TextField>, (min, max): (f32, f32), fallback: f32| {
            number(field, cx).map_or(fallback, |value| value.clamp(min, max))
        };
        FontOptions {
            family: self.families.get(self.family.read(cx).selected()).cloned().unwrap_or(current.family),
            size: parse(&self.size, SIZE_RANGE, DEFAULT_SIZE),
            spacing: Spacing { line: parse(&self.line_spacing, LINE_SPACING_RANGE, DEFAULT_LINE_SPACING), letter: self.letters },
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
            theme.editor_line_spacing = Some(options.spacing.line);
            theme.editor_letter_spacing = Some(options.spacing.letter);
            theme.editor_ligatures = options.ligatures;
            theme.editor_weight = gpui::FontWeight(f32::from(options.weight));
            theme.editor_bold_weight = gpui::FontWeight(f32::from(options.bold_weight));
            theme.editor_fallback = options.fallback.clone();
            theme.editor_features = options.features.clone();
        });
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.show_options(&FontOptions::current(cx.theme()), cx);
    }

    /// Shows `options` on the page (`updateOptionsList`).
    fn show_options(&mut self, options: &FontOptions, cx: &mut Context<Self>) {
        let typography = self.typography;
        let scroll = self.scroll.clone();
        let scrollbar = self.scrollbar.clone();
        let (preview, previewed) = (self.preview.take(), self.previewed.take());
        let watched = std::mem::take(&mut self._preview);
        let mut recent = std::mem::take(&mut self.recent_features);
        *self = Self::with_options(options, cx);
        recent.extend(std::mem::take(&mut self.recent_features));
        self.recent_features = recent;
        (self.preview, self.previewed, self._preview) = (preview, previewed, watched);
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
        // `TextFieldValueEditor`: a text that is no valid number has the error's outline and tooltip.
        let field = BorderedField::new(self.letter_spacing.clone(), letter_width);
        let letter_spacing = if self.valid_letter_spacing(cx).is_some() {
            field.into_any_element()
        } else {
            let (min, max) = LETTER_SPACING_RANGE;
            let error = text(APPLICATION, "editbox.letter.spacing.error", &[&letter_spacing_text(min), &letter_spacing_text(max)], cx);
            let field = div().id("letter-spacing").child(field.outline(Some(Outline::Error)));
            HelpTooltip::new(error).wrap(field, "letter-spacing").into_any_element()
        };
        let help = message(APPLICATION, "editbox.letter.spacing.help", cx);
        let letter_help = context_help_for("letter-spacing-help", help, window, cx);
        let help = message(APPLICATION, "ligatures.tooltip", cx);
        let ligatures_help = div().id("ligatures-help").relative().child(context_help());
        let ligatures_help = HelpTooltip::new(help).install_on(ligatures_help, "ligatures-help", window, cx).into_any_element();
        let family_width = self.family.read(cx).preferred_width(window, cx);
        let rows = vec![
            Row::labeled("Font:", vec![Cell::field(self.family.clone(), family_width).searchable_items(self.families.clone())]),
            Row::labeled(
                "Size:",
                vec![
                    Cell::field(BorderedField::new(self.size.clone(), size_width), size_width),
                    Cell::label("Line height:", window, cx),
                    Cell::field(BorderedField::new(self.line_spacing.clone(), size_width), size_width),
                ],
            ),
            Row::labeled("Letter spacing:", vec![Cell::field(letter_spacing, letter_width).gap(SMALL_GAP), Cell::icon(letter_help)])
                .bottom_gap(SMALL_ROW_GAP),
            Row::new(vec![
                Cell::checkbox(ligatures, checkbox_width).gap(SMALL_GAP).searchable(ligatures_label),
                Cell::icon(ligatures_help),
            ])
            .bottom_gap(SMALL_ROW_GAP),
        ];
        layout(rows, None, window, cx)
    }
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
        // `widthGroup("TypographySettingsCombo")`.
        let combos = [&self.main_weight, &self.bold_weight, &self.fallback];
        let width = combos.iter().map(|combo| combo.read(cx).preferred_width(window, cx)).fold(0., f32::max);
        for combo in combos {
            combo.update(cx, |combo, _| combo.lay_out(width));
        }
        let rows = vec![
            Row::labeled(main, vec![Cell::combo(self.main_weight.clone(), width).searchable_items(weights.clone())]),
            Row::labeled(bold, vec![Cell::combo(self.bold_weight.clone(), width).searchable_items(weights)]).bottom_gap(SMALL_ROW_GAP),
            // `navigateToColorSchemeTextSettings`.
            Row::comment_at(message(APPLICATION, "settings.editor.font.bold.weight.hint", cx), label_column)
                .on_link(cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(DEFAULT_TEXT))),
            Row::labeled(fallback, vec![Cell::field(self.fallback.clone(), width).searchable_items(self.fallbacks.clone())]),
            Row::comment_at(message(APPLICATION, "label.fallback.fonts.list.description", cx), label_column),
        ];
        let (form, _, mut height) = layout(rows, None, window, cx);
        let mut group = div().relative().child(form);
        if !self.features.is_empty() {
            // The variants' title, then their check boxes indented under it.
            let title = Cell::label(message(APPLICATION, "settings.editor.font.character.variants", cx), window, cx);
            let title_top = height + jolt_ui::form_layout::COMPONENT_GAP;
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
                let id = SharedString::from(format!("variant-{}", self.features[index].0));
                let check = div().id(id.clone()).child(check);
                let check = HelpTooltip::panel(self.variant_popup(&self.features[index].0, cx)).wrap(check, id);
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
        // The splitter honors the options' minimum: their form with its insets, without room for the scroll bar
        // (`scrollPane.minimumSize`).
        let options_width = 5. + 5. + form_width + 5.;
        // In the options' panel (5 pixels in): the form inside a 5 pixel border; the panel under
        // it after the last row's small gap, its comment 6 pixels down; then, 20 pixels down,
        // the collapsible "Typography Settings" (`CollapsibleTitledSeparatorImpl`): a chevron,
        // the title and a line to the right edge.
        let comment_top = 5. + form_height + SMALL_ROW_GAP + 6.;
        let to_reader_mode = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(GoToPage("editor.reader.mode")));
        let comment = "See line height and ligatures also in <a>Reader mode</a>";
        let (comment, _) = jolt_ui::form_layout::linked_comment(comment, Some(Rc::new(to_reader_mode)), cx);
        let group_top = comment_top - 6. + 56. + 20. - 1.;
        // `createCustomComponent`'s second row, shown while the options aren't the defaults (`ActionLink.autoHideOnDisable`).
        let restore = (options != FontOptions::defaults()).then(|| {
            let restore = cx.listener(|page, _: &gpui::ClickEvent, _, cx| page.show_options(&FontOptions::defaults(), cx));
            Cell::link("restore-defaults", message(APPLICATION, "settings.editor.font.restored.defaults", cx), restore, window, cx)
        });
        let title = message(APPLICATION, "settings.editor.font.typography.settings", cx);
        let title_text = title.clone();
        // To the form's right edge (`AlignX.FILL`), the bar beside the viewport or over it.
        let bar_room = if scrollbar::style(cx) == scrollbar::Style::Legacy { SCROLL_BAR } else { 0. };
        let group_width = options_width - 5. - 5. - 5. + CollapsibleSeparator::LEFT_INSET - bar_room;
        let mut content_height = group_top + 29. + 5.;
        let page = cx.weak_entity();
        let mut options_content =
            div()
                .relative()
                .w(px(options_width - 5. - bar_room))
                .child(div().absolute().left(px(5.)).top(px(5.)).w(px(form_width)).h(px(form_height)).child(form))
                .child(div().absolute().left(px(5.)).top(px(comment_top)).child(comment))
                .children(restore.map(|link| div().absolute().left(px(5.)).top(px(comment_top + 15. + 6. + 6.)).child(link.element)))
                .child(div().absolute().left(px(5. - CollapsibleSeparator::LEFT_INSET)).top(px(group_top)).child(
                    CollapsibleSeparator::new("typography", title, self.typography, group_width, move |expanded, _, cx| {
                        page.update(cx, |page, cx| {
                            page.typography = expanded;
                            cx.notify();
                        })
                        .ok();
                    }),
                ));
        // The title's label, inside its insets.
        let title_size = gpui::size(CollapsibleSeparator::label_width(&title_text, window, cx), 29.);
        let title_bounds = gpui::Bounds::new(gpui::point(5. - CollapsibleSeparator::LEFT_INSET, group_top), title_size);
        let (top, left, bottom, right) = CollapsibleSeparator::label_insets();
        let title_insets = crate::form::Padding { top, left, bottom, right };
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
            .on_key_down(cx.listener(|this, event, window, cx| this.step(event, window, cx)))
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
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll)
                            .child(options_content.h(px(content_height))),
                        &self.scroll,
                        &self.scrollbar,
                        cx,
                    )
                    .size_full(),
                ),
            )
            .child(self.preview(&options, options_width.max(PROPORTION * 600.), window, cx))
    }
}

impl EventEmitter<GoToPage> for FontPage {}
impl EventEmitter<GoToOption> for FontPage {}

/// The characters whose glyphs a variant may change (`AppFontOptionsPanel.previewChars`).
fn preview_characters() -> String {
    ('!'..='~').map(String::from).collect::<Vec<_>>().join(", ")
}

/// `FontDiffPopup.programmingLigatures`.
const PROGRAMMING_LIGATURES: &[&str] = &[
    "==", "===", "!=", "!==", "!~", "<>", "<=", ">=", "<=>", "->", "=>", "<-", "<--", "-->", "<->", "->>", "<<-", "|->", "~>", "<~", "<~>",
    "<~~", "~~>", "&&", "||", "!!", "??", "?.", "?:", "<<", ">>", ">>>", "<<<", ":=", "::=", "+=", "-=", "*=", "/=", "//=", "%=", "&=",
    "|=", "||=", "^=", "//", "///", "/*", "*/", "/**", "<!--", "{-", "-}", "\\\\", "::", ":::", "..", ".-", "...", "..=", "..-", "..<",
    ":-", "-:-", ":>:", ":<:", ".=", "++", "+++", "--", "**", "***", "%%", "##", "###", "<*>", "<$>", "<+>", "<<=", ">>=", "=<<", "~=",
    "=~", "[|", "|]", "/\\", "\\/", "|>", "<|", "<|>", "{|", "|}", "[<", ">]", "{.", ".}", "[]", "()", "{}", "</", "/>", "<?", "?>", "<%",
    "%>", "#[", "#(", "#![", "@_", "__", "0x",
];

/// What `variant` shows in another way than `base` (`FontDiffPopup.diffForFeatures`).
fn changed_characters(base: &Font, variant: &Font, window: &Window) -> String {
    let glyphs = |text: &str| (glyphs(text, base, window), glyphs(text, variant, window));
    let characters = preview_characters();
    let characters = characters.chars().map(String::from).filter(|character| {
        let (base, variant) = glyphs(character);
        base != variant
    });
    let characters = characters.collect::<Vec<_>>().join(" ");
    let ligatures = PROGRAMMING_LIGATURES.iter().copied().filter(|ligature| {
        let (base, variant) = glyphs(ligature);
        base.iter().zip(&variant).all(|(base, variant)| base != variant)
    });
    let ligatures = ligatures.collect::<Vec<_>>().join(" ");
    if characters.is_empty() { ligatures } else { format!("{characters} {ligatures}") }
}

impl FontPage {
    /// The popup of a character variant's check box: what the variant changes, without and with it (`FontDiffPopup`).
    fn variant_popup(&self, feature: &str, cx: &App) -> impl Fn(&mut Window, &mut App) -> Option<PopupPanel> + 'static {
        let options = self.options(cx);
        let feature = feature.to_owned();
        move |window, cx| {
            let font = |features: &[String]| {
                let weight = FontWeight(f32::from(options.weight));
                jolt_ui::styled_editor_font(&options.family, options.ligatures, weight, features, options.fallback.as_ref())
            };
            let (base, variant) = (font(&[]), font(std::slice::from_ref(&feature)));
            let sample = SharedString::from(changed_characters(&base, &variant, window));
            if sample.trim().is_empty() {
                return None;
            }
            let labels = ["default", "variant"].map(|key| message(APPLICATION, &format!("settings.editor.font.diff.popup.{key}"), cx));
            let theme = cx.theme();
            let ui_font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            let label_width = |label: &SharedString| f32::from(java_string_width(label, &ui_font, theme.ui_font_size, window));
            let label_width = label_width(&labels[0]).max(label_width(&labels[1]));
            let label_metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
            // The font's whole size, in a text area, which has room for its caret.
            let size = px(options.size.trunc());
            let metrics = FontMetrics::new(&options.family, size, FontWeight::NORMAL, cx);
            let sample_width = f32::from(java_string_width(&sample, &base, size, window)) + 1.;
            // Two rows of a panel in `PANEL_REGULAR_INSETS`, each a label and the text on one baseline.
            let ascent = label_metrics.ascent.max(metrics.ascent);
            let row = ascent + (label_metrics.height - label_metrics.ascent).max(metrics.height - metrics.ascent);
            let row = row as f32 + 2. * COMPONENT_GAP;
            let width = 2. * PANEL_INSETS.1 + label_width + SMALL_GAP + sample_width;
            let render = {
                let family = options.family.clone();
                move |_: &mut Window, cx: &mut App| {
                    let theme = cx.theme();
                    let color = theme.color_or("TextArea.foreground", 0xBCBEC4);
                    let metrics = FontMetrics::new(&family, size, FontWeight::NORMAL, cx);
                    let label_color = theme.color_or("Label.infoForeground", 0x73767C);
                    let mut panel = div().relative().size_full().bg(theme.color_or("Panel.background", 0x2B2D30));
                    for (index, (label, font)) in labels.iter().zip([&base, &variant]).enumerate() {
                        let baseline = (PANEL_INSETS.0 + index as f32 * row + COMPONENT_GAP) as i32 + ascent;
                        panel = panel.child(text_at(label.clone(), PANEL_INSETS.1, baseline, theme.ui_font_size, label_color, cx)).child(
                            div()
                                .absolute()
                                .left(px(PANEL_INSETS.1 + label_width + SMALL_GAP))
                                .top(metrics.top_for_baseline(baseline))
                                .line_height(metrics.line_height())
                                .font(font.clone())
                                .text_size(size)
                                .text_color(color)
                                .whitespace_nowrap()
                                .child(sample.clone()),
                        );
                    }
                    panel.into_any_element()
                }
            };
            Some(PopupPanel { size: gpui::size(px(width), px(2. * (PANEL_INSETS.0 + row))), render: Rc::new(render) })
        }
    }

    /// The preview's editor, in the font of `options`.
    fn preview_editor(&mut self, options: &FontOptions, window: &mut Window, cx: &mut Context<Self>) -> Entity<Editor> {
        let font = options.editor_font();
        if let Some(preview) = &self.preview {
            if self.previewed.as_ref() != Some(&font) {
                self.previewed = Some(font.clone());
                preview.update(cx, |preview, cx| preview.set_font(font, window, cx));
            }
            return preview.clone();
        }
        let text = AppProperties::get(PREVIEW_TEXT_KEY).and_then(|text| text.as_str().map(str::to_owned));
        let preview = cx.new(|cx| {
            let mut preview = Editor::font_sample(text.as_deref().unwrap_or(PREVIEW), window, cx);
            preview.set_font(font.clone(), window, cx);
            preview
        });
        self.previewed = Some(font);
        self._preview = vec![
            cx.subscribe_in(&preview, window, |this, _, event: &EditorEvent, window, cx| {
                if let EditorEvent::ContentPopup { position } = event {
                    this.show_preview_menu(*position, window, cx);
                }
            }),
            // `TOGGLE_BOLD_SHORTCUT`, which the editor has before the keymap's shortcuts.
            cx.intercept_keystrokes({
                let preview = preview.clone();
                move |event, window, cx| {
                    let keys = &event.keystroke;
                    if keys.key == "b" && keys.modifiers == Modifiers::control() && preview.focus_handle(cx).is_focused(window) {
                        preview.update(cx, |preview, cx| preview.toggle_bold_font(cx));
                        cx.stop_propagation();
                    }
                }
            }),
            // `FontEditorPreview.disposeUIResources`.
            cx.on_release(|this, cx| {
                if let Some(preview) = &this.preview {
                    let text = preview.read(cx).raw_preview_text();
                    let is_own = !text.is_empty() && text != PREVIEW;
                    if is_own || AppProperties::get(PREVIEW_TEXT_KEY).is_some() {
                        AppProperties::set(PREVIEW_TEXT_KEY, if is_own { text.into() } else { serde_json::Value::Null });
                    }
                }
            }),
        ];
        self.preview = Some(preview.clone());
        preview
    }

    /// The editors' popup menu with what works without a file, then the preview's own actions (`registerActions`).
    fn show_preview_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else { return };
        let (selects, in_columns, is_own) = {
            let preview = preview.read(cx);
            let in_columns = preview.edit_menu_state(window, cx).is_some_and(|state| state.column_mode);
            (preview.has_selection(), in_columns, preview.raw_preview_text() != PREVIEW)
        };
        let mut entries = present(ActionGroups::entries_at("EditorPopupMenu", "EditorPopup", cx), &|item: &mut MenuItem| {
            let is_shown = match item.id.as_ref() {
                "$Cut" | "$Copy" | "CopyAsPlainText" => selects,
                "$Paste" | "Copy.Paste.Special" | "EditorPasteSimple" => true,
                "EditorToggleColumnMode" => {
                    item.icon = if in_columns { MenuIcon::Checked } else { MenuIcon::Unchecked };
                    true
                }
                _ => false,
            };
            item.set_enabled(is_shown);
            is_shown
        });
        for (id, icon) in [(RESTORE_TEXT, Some("AllIcons.Actions.Rollback")), (TOGGLE_BOLD, None)] {
            if if id == RESTORE_TEXT { is_own } else { selects } {
                let mut item = MenuItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default());
                if let Some(path) = icon.and_then(jolt_icons::action_icon) {
                    item.icon = MenuIcon::Path(path.into());
                }
                entries.push(MenuEntry::Item(item));
            }
        }
        let chosen = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            preview.update(cx, |preview, cx| match id.as_ref() {
                RESTORE_TEXT => preview.restore_preview_text(PREVIEW, cx),
                TOGGLE_BOLD => preview.toggle_bold_font(cx),
                _ => window.dispatch_action(Box::new(PerformAction { id: id.clone() }), cx),
            });
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    /// The preview (`FontEditorPreview`): its editor between one pixel lines, above its hint.
    fn preview(&mut self, options: &FontOptions, left: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editor = self.preview_editor(options, window, cx);
        let hint = message(APPLICATION, "settings.editor.font.preview.hint", cx);
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let background = jolt_ui::current_theme::editor::background(theme);
        let hint_color = theme.color_or("Label.infoForeground", 0x73767C);
        let hint_size = theme.ui_font_size - px(2.);
        let hint_metrics = FontMetrics::new(&theme.ui_font_family, hint_size, FontWeight::NORMAL, cx);
        let area = div().absolute().left_0().right_0().top_0().bottom(px(HINT_HEIGHT)).overflow_hidden().child(editor);
        div()
            .absolute()
            .left(px(left + DIVIDER))
            .right_0()
            .top(px(1.))
            .bottom_0()
            .border_l_1()
            .border_r_1()
            .border_color(border)
            .bg(background)
            .child(area)
            .child(div().absolute().left_0().right_0().bottom_0().h(px(HINT_HEIGHT)).child(text_at(
                hint,
                15.,
                hint_metrics.string_y(HINT_HEIGHT as i32),
                hint_size,
                hint_color,
                cx,
            )))
            .children(self.menu.render(window))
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
