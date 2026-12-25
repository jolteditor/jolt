// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontDescriptionPanel.kt
// - platform/platform-impl/src/com/intellij/application/options/colors/CompositeColorDescriptionPanel.java
// - platform/platform-impl/src/com/intellij/application/options/colors/CustomizedSwitcherPanel.java

//! The controls of an option of a color page: its font style and colors, what it inherits, and buttons that take changes back.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use jolt_theme::{Color, EffectType, TextAttributes};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::color_panel::{ColorChosen, ColorPanel};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form_layout::{MEDIUM_ROW_GAP, SMALL_GAP};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::text_metrics::{TEXT_PANE_CARET_WIDTH, java_string_width};
use jolt_ui::wrapped_text::{Run, WrappedText};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics};

use super::model::SchemeOption;
use super::value::{Channel, Value, is_bold, is_italic};
use crate::font_families::{self, FontList};
use crate::form::{Cell, Padding, Row, layout};
use crate::text::text;

const APPLICATION: &str = "messages.ApplicationBundle";
const IDE: &str = "messages.IdeBundle";

/// The effects in the order of the list, by the names of their texts (`myEffectsMap`).
const EFFECTS: [(&str, EffectType); 7] = [
    ("underscored", EffectType::LineUnderscore),
    ("boldunderscored", EffectType::BoldLineUnderscore),
    ("underwaved", EffectType::WaveUnderscore),
    ("bordered", EffectType::Boxed),
    ("strikeout", EffectType::Strikeout),
    ("bold.dottedline", EffectType::BoldDottedLine),
    ("faded", EffectType::Faded),
];

/// The gap of `CustomizedSwitcherPanel`'s `FlowLayout`.
const FLOW_GAP: f32 = 5.;
/// The insets of the panel (`JBUI.Borders.empty(4, 0, 4, 4)`) and of the form in it (`empty(0, 10, 10, 10)`).
const PANEL_INSETS: Padding = Padding { top: 4., left: 0., bottom: 4., right: 4. };
const FORM_INSETS: Padding = Padding { top: 0., left: 10., bottom: 10., right: 10. };
/// The insets of the text about the inheritance.
const TEXT_INSETS: Padding = Padding { top: 4., left: 0., bottom: 4., right: 4. };
const REVERT_ICON: &str = "expui/diff/revert@14x14.svg";
/// `AllIcons.Diff.Revert`, which is as wide.
const REVERT_ICON_SIZE: f32 = 14.;
/// `RevertButton`: the icon's height, and room for the border of the hovered button.
const REVERT_SIZE: f32 = REVERT_ICON_SIZE + 4.;
/// `CONTRAST_WARNING_WRAP_LENGTH`.
const CONTRAST_WARNING_COLUMNS: usize = 25;

/// Where an option inherits from: the option's name with arrows between its groups, and the name of its page.
#[derive(Clone, Debug, PartialEq)]
pub struct Inherits {
    pub option: SharedString,
    pub page: Option<SharedString>,
    pub attributes: Option<TextAttributes>,
}

/// An option with what the scheme has for it.
#[derive(Clone)]
pub struct Shown {
    pub option: SchemeOption,
    pub value: Value,
    pub baseline: Value,
    pub inherits: Option<Inherits>,
    pub low_contrast: Option<f64>,
}

pub enum DescriptionEvent {
    Changed(Value),
    /// Go to the option that this one inherits from.
    OpenInherited,
}

/// `ColorAndFontDescriptionPanel`.
pub struct DescriptionPanel {
    shown: Option<Shown>,
    /// Whether it is in a `CompositeColorDescriptionPanel`, which shows nothing where no option is chosen.
    is_composite: bool,
    foreground: Entity<ColorPanel>,
    background: Entity<ColorPanel>,
    error_stripe: Entity<ColorPanel>,
    effects: Entity<ColorPanel>,
    effect: Entity<ComboBox>,
    font_family: Entity<ComboBox>,
    /// The colors that were unchecked, for when they are checked again.
    kept: HashMap<&'static str, TextAttributes>,
    /// The text about the inheritance, which keeps its room while hidden.
    inherits: Option<Inherits>,
    /// The width while nothing is shown (`CompositeColorDescriptionPanel.resetDefault` freezes it).
    width: Option<f32>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DescriptionEvent> for DescriptionPanel {}

fn application(key: &str, cx: &App) -> SharedString {
    text(APPLICATION, key, &[], cx)
}

/// `JBColor.WHITE`, which stands for no color.
fn white(cx: &App) -> Color {
    let theme = cx.theme();
    if !theme.is_dark() {
        return Color::WHITE;
    }
    let [r, g, b] = jolt_ui::color_util::channels(jolt_ui::current_theme::list::background(theme));
    Color::rgb(r, g, b)
}

/// The color that marks what the user changed (`MODIFIED_ITEM_FOREGROUND`).
pub fn modified_foreground(cx: &App) -> gpui::Hsla {
    let theme = cx.theme();
    theme.color_or("Tree.modifiedItemForeground", if theme.is_dark() { 0x589DF6 } else { 0x0000FF })
}

fn color_of(channel: Channel, attributes: &TextAttributes) -> Option<Color> {
    match channel {
        Channel::Foreground => attributes.foreground,
        Channel::Background => attributes.background,
        Channel::ErrorStripe => attributes.error_stripe,
        Channel::Effects => attributes.effect_color,
        Channel::Bold | Channel::Italic => None,
    }
}

fn set_color(channel: Channel, attributes: &mut TextAttributes, color: Option<Color>) {
    match channel {
        Channel::Foreground => attributes.foreground = color,
        Channel::Background => attributes.background = color,
        Channel::ErrorStripe => attributes.error_stripe = color,
        Channel::Effects => attributes.effect_color = color,
        Channel::Bold | Channel::Italic => {}
    }
}

/// The names of the texts of a channel's box and of the button that takes its changes back.
fn text_keys(channel: Channel) -> (&'static str, &'static str) {
    match channel {
        Channel::Bold => ("checkbox.font.bold", "color.option.revert.font.style"),
        Channel::Italic => ("checkbox.font.italic", "color.option.revert.font.style"),
        Channel::Foreground => ("checkbox.color.foreground", "color.option.revert.foreground"),
        Channel::Background => ("checkbox.color.background", "color.option.revert.background"),
        Channel::ErrorStripe => ("checkbox.color.error.stripe.mark", "color.option.revert.error.stripe"),
        Channel::Effects => ("checkbox.color.effects", "color.option.revert.effects"),
    }
}

impl DescriptionPanel {
    pub fn new(is_composite: bool, cx: &mut Context<Self>) -> Self {
        let panels = [Channel::Foreground, Channel::Background, Channel::ErrorStripe, Channel::Effects].map(|channel| {
            let panel = cx.new(ColorPanel::new);
            let chosen = cx.subscribe(&panel, move |this, _, event: &ColorChosen, cx| {
                this.change(cx, |value| set_color(channel, &mut value.attributes, Some(event.0)));
            });
            (panel, chosen)
        });
        let [foreground, background, error_stripe, effects] = panels;
        let effect_names: Vec<SharedString> = EFFECTS.iter().map(|(name, _)| application(&format!("combobox.effect.{name}"), cx)).collect();
        let effect = cx.new(|cx| {
            let mut combo = ComboBox::new(effect_names, 0, cx);
            combo.set_list_popup();
            combo
        });
        let effect_chosen = cx.subscribe(&effect, |this, _, event: &ComboBoxEvent, cx| {
            let ComboBoxEvent::Changed(index) = event;
            let effect = EFFECTS[*index].1;
            this.change(cx, |value| value.attributes.effect_type = effect);
        });
        let mut families = vec![SharedString::from("<None>")];
        families.extend(font_families::names(FontList::Editor, None, true, cx));
        let font_family = cx.new(|cx| {
            let mut combo = ComboBox::new(families.clone(), 0, cx);
            font_families::set_up_family_combo(&mut combo, &families, font_families::ITEM_WIDTH, cx);
            combo
        });
        Self {
            shown: None,
            is_composite,
            foreground: foreground.0,
            background: background.0,
            error_stripe: error_stripe.0,
            effects: effects.0,
            effect,
            font_family,
            kept: HashMap::new(),
            inherits: None,
            width: None,
            _subscriptions: vec![foreground.1, background.1, error_stripe.1, effects.1, effect_chosen],
        }
    }

    fn panel(&self, channel: Channel) -> &Entity<ColorPanel> {
        match channel {
            Channel::Background => &self.background,
            Channel::ErrorStripe => &self.error_stripe,
            Channel::Effects => &self.effects,
            Channel::Foreground | Channel::Bold | Channel::Italic => &self.foreground,
        }
    }

    /// Shows an option (`reset`), or nothing where none is chosen (`resetDefault`).
    pub fn show(&mut self, shown: Option<Shown>, cx: &mut Context<Self>) {
        if let Some(shown) = &shown {
            let kept = self.kept.get(shown.option.key);
            for channel in [Channel::Foreground, Channel::Background, Channel::ErrorStripe, Channel::Effects] {
                let own = color_of(channel, &shown.value.attributes);
                let color = own.or_else(|| color_of(channel, kept?)).unwrap_or_else(|| white(cx));
                self.panel(channel).clone().update(cx, |panel, cx| {
                    panel.set_color(Some(color), cx);
                    panel.set_with_opacity(shown.option.has_opacity(), cx);
                    panel.set_enabled(own.is_some(), cx);
                    panel.set_editable(!shown.value.inherited, cx);
                });
            }
            let effect = EFFECTS.iter().position(|(_, effect)| *effect == shown.value.attributes.effect_type).unwrap_or(0);
            let has_effect = shown.value.attributes.effect_color.is_some();
            self.effect.update(cx, |combo, cx| {
                combo.set_selected(effect, cx);
                combo.set_enabled(has_effect, cx);
            });
            self.font_family.update(cx, |combo, cx| combo.set_enabled(!shown.value.inherited, cx));
            if let Some(inherits) = &shown.inherits {
                self.inherits = Some(inherits.clone());
            }
        } else if !self.is_composite {
            for channel in [Channel::Foreground, Channel::Background, Channel::ErrorStripe, Channel::Effects] {
                self.panel(channel).clone().update(cx, |panel, cx| {
                    panel.set_color(None, cx);
                    panel.set_enabled(false, cx);
                });
            }
            self.effect.update(cx, |combo, cx| combo.set_enabled(false, cx));
        }
        self.shown = shown;
        cx.notify();
    }

    /// Forgets the unchecked colors, as another scheme has others.
    pub fn forget(&mut self) {
        self.kept.clear();
    }

    /// The scheme gets the changed option; what it inherits is as it was before (`apply`).
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Value)) {
        let Some(shown) = self.shown.clone() else { return };
        let mut value = shown.value.clone();
        if value.inherited {
            // Only the list of effects still takes a choice then: it shows the inherited one again.
            self.show(Some(shown), cx);
            return;
        }
        change(&mut value);
        cx.emit(DescriptionEvent::Changed(value));
    }

    /// Checks or unchecks a box of a part.
    fn check(&mut self, channel: Channel, on: bool, cx: &mut Context<Self>) {
        let Some(option) = self.shown.as_ref().map(|shown| shown.option) else { return };
        let color = self.panel(channel).read(cx).color();
        if !on {
            set_color(channel, self.kept.entry(option.key).or_default(), color);
        }
        self.change(cx, |value| match channel {
            Channel::Bold => value.attributes.font_style = super::value::font_style(on, is_italic(value.attributes.font_style)),
            Channel::Italic => value.attributes.font_style = super::value::font_style(is_bold(value.attributes.font_style), on),
            _ => set_color(channel, &mut value.attributes, color.filter(|_| on)),
        });
    }

    fn inherit(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let mut value = Value { inherited: false, ..shown.value.clone() };
        if on && let Some(attributes) = shown.inherits.as_ref().and_then(|inherits| inherits.attributes.clone()) {
            value = Value { attributes, inherited: true };
            self.kept.remove(shown.option.key);
        }
        cx.emit(DescriptionEvent::Changed(value));
    }

    /// Takes the changes of parts back (`revertChannel`).
    fn revert(&mut self, channels: &[Channel], cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let mut value = shown.value.clone();
        for channel in channels {
            value.copy(*channel, &shown.baseline.attributes);
            if let Some(kept) = self.kept.get_mut(shown.option.key) {
                set_color(*channel, kept, None);
            }
        }
        cx.emit(DescriptionEvent::Changed(value));
    }

    /// Has the option inherit as it did at first, or not (`revertInheritance`).
    fn revert_inheritance(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let mut value = shown.baseline.clone();
        if value.inherited
            && let Some(attributes) = shown.inherits.as_ref().and_then(|inherits| inherits.attributes.clone())
        {
            value.attributes = attributes;
        }
        self.kept.remove(shown.option.key);
        cx.emit(DescriptionEvent::Changed(value));
    }

    /// A button that takes changes back, in a slot that is there without it too (`RevertButton`).
    fn revert_cell(
        &self,
        id: &'static str,
        text: SharedString,
        shows: bool,
        revert: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Cell {
        let button = shows.then(|| {
            let click = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| revert(this, cx));
            ActionButton::new(id, REVERT_ICON).icon_size(px(REVERT_ICON_SIZE)).size(px(REVERT_SIZE)).tooltip(text).on_click(click)
        });
        let mut cell = Cell::new(div().size_full().children(button), REVERT_SIZE, REVERT_SIZE, Padding::default(), None);
        // `VerticalComponentGap.NONE`.
        cell.is_panel = true;
        cell
    }

    /// The box of a part.
    fn check_cell(&self, channel: Channel, shown: &Shown, window: &Window, cx: &mut Context<Self>) -> Cell {
        let label = application(text_keys(channel).0, cx);
        let attributes = &shown.value.attributes;
        let checked = match channel {
            Channel::Bold => is_bold(attributes.font_style),
            Channel::Italic => is_italic(attributes.font_style),
            _ => color_of(channel, attributes).is_some(),
        };
        let changed = shown.value.is_changed(channel, &shown.baseline);
        let this = cx.weak_entity();
        let check = CheckBox::new(text_keys(channel).0, label.clone(), checked)
            .enabled(shown.option.has(channel) && !shown.value.inherited)
            .color(changed.then(|| modified_foreground(cx)))
            .on_toggle(move |on, _, cx| _ = this.update(cx, |this, cx| this.check(channel, on, cx)));
        Cell::checkbox(check, CheckBox::width(&label, window, cx))
    }

    fn color_row(
        &self,
        channel: Channel,
        shown: &Shown,
        revert: fn(&mut Self, &mut Context<Self>),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let changed = shown.value.is_changed(channel, &shown.baseline);
        let key = text_keys(channel).1;
        Row::new(vec![
            self.check_cell(channel, shown, window, cx).resizable(),
            self.revert_cell(key, application(key, cx), changed, revert, cx),
            Cell::field(self.panel(channel).clone(), ColorPanel::width(window, cx)),
        ])
    }

    /// The rows for `shown`, the last ones `width` wide where it is known.
    fn rows(&self, shown: &Shown, width: Option<f32>, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let changed = |channel| shown.value.is_changed(channel, &shown.baseline);
        let font_changed = changed(Channel::Bold) || changed(Channel::Italic);
        let font_key = text_keys(Channel::Bold).1;
        let revert_font = |this: &mut Self, cx: &mut Context<Self>| this.revert(&[Channel::Bold, Channel::Italic], cx);
        let mut rows = vec![Row::new(vec![
            self.revert_cell(font_key, application(font_key, cx), font_changed, revert_font, cx),
            self.check_cell(Channel::Bold, shown, window, cx),
            self.check_cell(Channel::Italic, shown, window, cx),
        ])];
        // `isFontFamiliesEnabled`.
        if shown.option.has(Channel::Bold) {
            let family_width = self.font_family.read(cx).preferred_width(window, cx);
            rows.push(Row::new(vec![
                Cell::label_enabled(application("primary.font", cx), !shown.value.inherited, window, cx)
                    .resizable()
                    .gap(crate::form::DEFAULT_GAP),
                self.revert_cell("revert-font", SharedString::default(), false, |_, _| {}, cx),
                Cell::field(self.font_family.clone(), family_width).unported(),
            ]));
        }
        rows.push(self.color_row(Channel::Foreground, shown, |this, cx| this.revert(&[Channel::Foreground], cx), window, cx));
        rows.push(self.color_row(Channel::Background, shown, |this, cx| this.revert(&[Channel::Background], cx), window, cx));
        rows.push(self.color_row(Channel::ErrorStripe, shown, |this, cx| this.revert(&[Channel::ErrorStripe], cx), window, cx));
        rows.push(self.color_row(Channel::Effects, shown, |this, cx| this.revert(&[Channel::Effects], cx), window, cx));
        // `AlignX.RIGHT`.
        rows.push(Row::new(vec![
            Cell::new(div(), 0., 0., Padding::default(), None).resizable().gap(0.),
            Cell::combo(self.effect.clone(), self.effect.read(cx).preferred_width(window, cx)),
        ]));
        rows.push(self.inherit_row(shown, window, cx).top_gap(MEDIUM_ROW_GAP));
        rows.push(Row::new(vec![self.inherits_cell(shown, width, window, cx)]));
        rows.extend(shown.low_contrast.map(|contrast| contrast_row(contrast, window, cx)));
        rows
    }

    fn inherit_row(&self, shown: &Shown, window: &Window, cx: &mut Context<Self>) -> Row {
        let changed = shown.value.inherited != shown.baseline.inherited;
        let key = "color.option.revert.inheritance";
        let revert = self.revert_cell(key, application(key, cx), changed, Self::revert_inheritance, cx);
        if shown.inherits.is_none() {
            return Row::new(vec![revert]);
        }
        let label = application("label.inherit.attributes", cx);
        let this = cx.weak_entity();
        let check = CheckBox::new("inherit", label.clone(), shown.value.inherited)
            .color(changed.then(|| modified_foreground(cx)))
            .on_toggle(move |on, _, cx| _ = this.update(cx, |this, cx| this.inherit(on, cx)));
        Row::new(vec![Cell::checkbox(check, CheckBox::width(&label, window, cx)), revert])
    }

    /// What the option inherits from, at the right: a link to the other option and its page's name (`setInheritanceInfo`).
    fn inherits_cell(&self, shown: &Shown, width: Option<f32>, window: &Window, cx: &mut Context<Self>) -> Cell {
        let theme = cx.theme();
        let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let Some(Inherits { option, page, .. }) = &self.inherits else {
            // An empty HTML paragraph is as tall as a line of the smaller font of its style sheet.
            let line = FontMetrics::new(&theme.ui_font_family, size - px(1.), FontWeight::NORMAL, cx).height as f32;
            return Cell::new(div(), 0., TEXT_INSETS.top + line + TEXT_INSETS.bottom, Padding::default(), None);
        };
        let line = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let page_text: SharedString = page.as_ref().map_or_else(|| "\u{a0}".into(), |page| format!("({page})").into());
        let widest =
            [option, &page_text].map(|text| f32::from(java_string_width(text, &font, size, window))).into_iter().fold(0., f32::max);
        let own = TEXT_INSETS.left + widest + TEXT_PANE_CARET_WIDTH + TEXT_INSETS.right;
        let height = TEXT_INSETS.top + 2. * line.height as f32 + TEXT_INSETS.bottom;
        let cell = |element: AnyElement| Cell::new(element, width.unwrap_or(own), height, Padding::default(), None);
        if shown.inherits.is_none() {
            return cell(div().into_any_element());
        }
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let plain = |text: SharedString| {
            div()
                .h(px(line.height as f32))
                .relative()
                .child(jolt_ui::form::text_at(text, 0., line.ascent, size, color, cx).relative())
                .into_any_element()
        };
        let (first, tooltip) = match page {
            Some(page) => {
                let this = cx.weak_entity();
                let link = LinkLabel::new("inherited", option.clone())
                    .html()
                    .on_click(move |_, _, cx| _ = this.update(cx, |_, cx| cx.emit(DescriptionEvent::OpenInherited)));
                (link.into_any_element(), text(IDE, "tooltip.inherited.editor.color.scheme", &[page, option], cx))
            }
            None => (plain(option.clone()), option.clone()),
        };
        let second = plain(page_text);
        let lines = div()
            .id("inheritance")
            .size_full()
            .pt(px(TEXT_INSETS.top))
            .pr(px(TEXT_PANE_CARET_WIDTH + TEXT_INSETS.right))
            .flex()
            .flex_col()
            .items_end()
            .child(first)
            .child(second);
        cell(HelpTooltip::new(tooltip).wrap(lines, "inheritance").into_any_element())
    }

    /// The panel in its room, and that room's width and least height.
    pub fn element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, f32, f32) {
        let gap = if self.is_composite { FLOW_GAP } else { 0. };
        let around = 2. * gap + PANEL_INSETS.left + PANEL_INSETS.right + FORM_INSETS.left + FORM_INSETS.right;
        // A value nobody can change.
        let fixed = Value { inherited: true, ..Value::default() };
        let nothing = Shown {
            option: super::model::color("", "", super::model::ColorKind::Foreground),
            baseline: fixed.clone(),
            value: fixed,
            inherits: None,
            low_contrast: None,
        };
        let Some(shown) = self.shown.clone().or_else(|| (!self.is_composite).then(|| nothing.clone())) else {
            let width = self.width.unwrap_or_else(|| {
                // Its preferred size as it was made: without the row of the font.
                let rows = self.rows(&nothing, None, window, cx);
                around + layout(rows, None, window, cx).1
            });
            return (div().w(px(width)).into_any_element(), width, 2. * gap);
        };
        let rows = self.rows(&shown, None, window, cx);
        let inner = layout(rows, None, window, cx).1;
        let rows = self.rows(&shown, Some(inner), window, cx);
        let (form, _, height) = layout(rows, Some(inner), window, cx);
        let width = around + inner;
        self.width = Some(width);
        let top = gap + PANEL_INSETS.top + FORM_INSETS.top;
        let least = top + height + FORM_INSETS.bottom + PANEL_INSETS.bottom + gap;
        let element = div()
            .w(px(width))
            .h_full()
            .overflow_hidden()
            .pt(px(top))
            .pl(px(gap + PANEL_INSETS.left + FORM_INSETS.left))
            .child(div().w(px(inner)).h(px(height)).child(form));
        (element.into_any_element(), width, least)
    }
}

/// A warning that the text is hard to read (`myContrastWarningRow`).
fn contrast_row(contrast: f64, window: &Window, cx: &App) -> Row {
    let warning = text(APPLICATION, "color.option.low.contrast.warning", &[&format!("{contrast:.1}")], cx);
    let theme = cx.theme();
    let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
    let run = Run::new(warning, font.clone(), theme.color_or("Label.foreground", 0xD1D3D9));
    // `DslLabel.getSupposedWidth`.
    let limit = CONTRAST_WARNING_COLUMNS as f32 * f32::from(java_string_width("0", &font, size, window));
    let height = jolt_ui::wrapped_text::height(&jolt_ui::wrapped_text::layout(std::slice::from_ref(&run), limit, size, false, window, cx));
    let ascent = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx).ascent;
    let mut icon = Cell::icon(jolt_ui::icon("expui/status/warning.svg")).gap(SMALL_GAP);
    icon.align_top = true;
    let text = Cell::new(WrappedText::new(vec![run], limit, size), limit, height, Padding::default(), Some(ascent));
    Row::new(vec![icon, text])
}
