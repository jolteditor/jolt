// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/application/options/editor/EditorOptionsPanel.kt (EditorOptionsPanel)
// - platform/lang-impl/src/com/intellij/application/options/editor/EditorCaretStopPolicyItem.kt (the lists' items)

//! Editor | General: the mouse, soft wraps, scrolling and what saving does.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_editor::{GeneralSettings, StripSpaces};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::{BorderedField, field_width};
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::popup_menu::ActionShortcuts;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::words::CaretStopBoundary;

use crate::form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, COMMENT_GAP, Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::message;

pub const ID: &str = "preferences.editor";

const BUNDLE: &str = "messages.ApplicationBundle";
/// `COLUMNS_LARGE` and `COLUMNS_TINY`, a number field's columns.
const LARGE: usize = 36;
pub(super) const TINY: usize = 6;

const WHEEL: &str = if cfg!(target_os = "macos") {
    "checkbox.enable.ctrl.mousewheel.changes.font.size.macos"
} else {
    "checkbox.enable.ctrl.mousewheel.changes.font.size"
};
/// `OsDefault.UNIX`'s hint.
const UNIX_DEFAULT: &str = if cfg!(target_os = "linux") {
    "combobox.item.hint.os.default.linux"
} else if cfg!(target_os = "macos") {
    "combobox.item.hint.os.default.mac"
} else {
    "combobox.item.hint.os.default.unix"
};
type Stops = (CaretStopBoundary, &'static str, Option<&'static str>);
/// `WordBoundary` and `LineBoundary`: the IDE's default first (`isIdeDefault`), then the order they are declared in; with
/// the system whose default each is, if any.
const WORD_STOPS: [Stops; 5] = [
    (CaretStopBoundary::Current, "combobox.item.stick.to.word.boundaries", Some("combobox.item.hint.ide.default")),
    (CaretStopBoundary::Start, "combobox.item.jump.to.word.start", Some("combobox.item.hint.os.default.windows")),
    (CaretStopBoundary::End, "combobox.item.jump.to.word.end", None),
    (CaretStopBoundary::Neighbor, "combobox.item.jump.to.neighboring.word", None),
    (CaretStopBoundary::Both, "combobox.item.stop.at.all.word.boundaries", None),
];
const LINE_STOPS: [Stops; 6] = [
    (CaretStopBoundary::Neighbor, "combobox.item.jump.to.neighboring.line", Some("combobox.item.hint.ide.default")),
    (CaretStopBoundary::None, "combobox.item.proceed.to.word.boundary", Some(UNIX_DEFAULT)),
    (CaretStopBoundary::Both, "combobox.item.stop.at.both.line.ends", Some("combobox.item.hint.os.default.windows")),
    (CaretStopBoundary::Current, "combobox.item.stay.on.current.line", None),
    (CaretStopBoundary::Start, "combobox.item.stop.at.line.start", None),
    (CaretStopBoundary::End, "combobox.item.stop.at.line.end", None),
];
const STRIP: [(StripSpaces, &str); 2] =
    [(StripSpaces::Changed, "combobox.strip.modified.lines"), (StripSpaces::Whole, "combobox.strip.all")];
const OFFSETS: [&str; 4] = [
    "label.vertical.scroll.offset.value",
    "label.vertical.scroll.jump.value",
    "label.horizontal.scroll.offset.value",
    "label.horizontal.scroll.jump.value",
];

/// The settings' four scroll numbers, in the page's order.
fn offsets(settings: &mut GeneralSettings) -> [&mut u32; 4] {
    let scrolling = &mut settings.scrolling;
    [&mut scrolling.vertical_offset, &mut scrolling.vertical_jump, &mut scrolling.horizontal_offset, &mut scrolling.horizontal_jump]
}

pub(super) fn field(text: &str, cx: &mut App) -> Entity<TextField> {
    cx.new(|cx| {
        let mut field = TextField::new(cx);
        field.set_text(text, cx);
        field
    })
}

pub(super) fn combo<'a>(keys: impl IntoIterator<Item = &'a str>, selected: usize, cx: &mut App) -> Entity<ComboBox> {
    let items = keys.into_iter().map(|key| message(BUNDLE, key, cx)).collect();
    cx.new(|cx| ComboBox::new(items, selected, cx))
}

/// `Panel.caretStopRow`'s list, each default's system in grey beside it.
fn stops(stops: &[Stops], selected: CaretStopBoundary, cx: &mut App) -> Entity<ComboBox> {
    let combo = combo(stops.iter().map(|(_, key, _)| *key), stops.iter().position(|(stops, ..)| *stops == selected).unwrap_or(0), cx);
    let hints = stops.iter().map(|(_, _, key)| key.map(|key| message(BUNDLE, key, cx).replace("{0}", "IDE").into())).collect();
    // `EditorCaretStopPolicyItem.createRenderer`: a line above the first that is no system's default.
    let line = stops.iter().position(|(_, _, key)| key.is_none()).map(|index| (index, "".into()));
    combo.update(cx, |combo, cx| {
        combo.set_list_popup();
        combo.set_secondary(hints, cx);
        combo.set_separators(line.into_iter().collect());
    });
    combo
}

/// `EditorOptionsPanel`.
pub struct EditorGeneralPage {
    settings: GeneralSettings,
    masks: Entity<TextField>,
    offsets: [Entity<TextField>; 4],
    wrap_indent: Entity<TextField>,
    /// Which lines are stripped, which stays so while none are (`StripTrailingSpacesProxy.lastChoice`).
    strip: Entity<ComboBox>,
    word_stops: Entity<ComboBox>,
    line_stops: Entity<ComboBox>,
    copy_scheme: Entity<ComboBox>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

/// The schemes to copy with, by name and as shown: the bundled ones, then the user's own (`EditorColorsManager.getAllSchemes`).
fn copied_schemes(cx: &App) -> Vec<(String, SharedString)> {
    let bundled = jolt_theme::EDITOR_SCHEMES.into_iter().map(|(name, shown)| (name.to_owned(), shown.into()));
    let schemes = jolt_ui::ColorSchemes::get(cx);
    bundled.chain(schemes.own().map(|scheme| (scheme.name.clone(), scheme.name.clone().into()))).collect()
}

impl EditorGeneralPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = GeneralSettings::get(cx);
        let masks = field(&settings.soft_wrap_masks, cx);
        let empty = message(BUNDLE, "soft.wraps.file.masks.empty.text", cx);
        masks.update(cx, |field, _| field.set_empty_text(empty));
        let offsets = offsets(&mut settings.clone()).map(|value| field(&value.to_string(), cx));
        let wrap_indent = field(&settings.wrap_extra_indent.to_string(), cx);
        let strip = combo(STRIP.map(|(_, key)| key), usize::from(settings.on_save.strip == StripSpaces::Whole), cx);
        let (scheme_names, shown): (Vec<String>, Vec<SharedString>) = copied_schemes(cx).into_iter().unzip();
        let active = message(BUNDLE, "combobox.richcopy.color.scheme.active", cx);
        let copied = scheme_names.iter().position(|name| settings.rich_copy_scheme.as_deref() == Some(name));
        let copy_scheme = std::iter::once(active).chain(shown).collect();
        let copy_scheme = cx.new(|cx| {
            let mut combo = ComboBox::new(copy_scheme, copied.map_or(0, |index| index + 1), cx);
            combo.set_measured(ACTIVE_SCHEME);
            combo
        });
        let (word_stops, line_stops) = (stops(&WORD_STOPS, settings.word_stops, cx), stops(&LINE_STOPS, settings.line_stops, cx));
        let mut subscriptions: Vec<_> = offsets
            .iter()
            .chain([&masks, &wrap_indent])
            .map(|field| cx.subscribe(field, |_, _, _: &TextFieldEvent, cx| cx.notify()))
            .collect();
        subscriptions.push(cx.subscribe(&strip, |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.on_save.strip = STRIP[*index].0;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(&word_stops, |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.word_stops = WORD_STOPS[*index].0;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(&line_stops, |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.line_stops = LINE_STOPS[*index].0;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(&copy_scheme, move |page, _, ComboBoxEvent::Changed(index), cx| {
            page.settings.rich_copy_scheme = index.checked_sub(1).map(|index| scheme_names[index].clone());
            cx.notify();
        }));
        Self {
            settings,
            masks,
            offsets,
            wrap_indent,
            strip,
            word_stops,
            line_stops,
            copy_scheme,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    /// The page's settings, with the numbers from their fields if they are ones.
    fn current(&self, cx: &App) -> GeneralSettings {
        let mut settings = self.settings.clone();
        settings.soft_wrap_masks = self.masks.read(cx).text().to_string();
        for (value, field) in offsets(&mut settings).into_iter().zip(&self.offsets) {
            *value = int_text_field::value(field, None, cx).and_then(|number| number.try_into().ok()).unwrap_or(*value);
        }
        let extra = &mut settings.wrap_extra_indent;
        *extra = int_text_field::value(&self.wrap_indent, None, cx).and_then(|number| number.try_into().ok()).unwrap_or(*extra);
        settings
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let mut settings = GeneralSettings::get(cx);
        self.current(cx) != settings
            || int_text_field::is_changed(&self.wrap_indent, settings.wrap_extra_indent, cx)
            || offsets(&mut settings).into_iter().zip(&self.offsets).any(|(value, field)| int_text_field::is_changed(field, value, cx))
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        self.settings = self.current(cx);
        cx.set_global(self.settings.clone());
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let (width, preferred_width) = (self.width, self.preferred_width);
        *self = Self { width, preferred_width, ..Self::new(cx) };
        cx.notify();
    }

    /// A check box, or a radio button of `group`, that sets something of the page.
    fn toggle(
        &self,
        key: &'static str,
        group: Option<&RadioGroup>,
        (checked, enabled): (bool, bool),
        set: fn(&mut Self, bool, &App),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let text = if key == RICH_COPY { rich_copy(cx) } else { message(BUNDLE, key, cx) };
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = match group {
            Some(group) => CheckBox::radio(key, text.clone(), checked).in_group(group),
            None => CheckBox::new(key, text.clone(), checked),
        };
        let check = check.enabled(enabled).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(page, checked, cx);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

/// A check box, or a radio button, of an option that Jolt doesn't have yet, as IntelliJ has it by default.
pub(super) fn unported(key: &'static str, radio: bool, checked: bool, enabled: bool, window: &Window, cx: &mut App) -> Cell {
    let text = message(BUNDLE, key, cx);
    let width = CheckBox::width(&text, window, cx);
    let make = if radio { CheckBox::radio } else { CheckBox::new };
    Cell::checkbox(make(key, text.clone(), checked).enabled(enabled).unported(), width).searchable(text)
}

/// `RichCopySettings.ACTIVE_GLOBAL_SCHEME_MARKER`.
const ACTIVE_SCHEME: &str = "__ACTIVE_GLOBAL_SCHEME__";
const RICH_COPY: &str = "checkbox.enable.richcopy.label";

fn rich_copy(cx: &mut App) -> SharedString {
    let shortcut = ActionShortcuts::text("$Copy", cx).map(|text| format!(" ({text})")).unwrap_or_default();
    message(BUNDLE, RICH_COPY, cx).replace("{0}", &shortcut).into()
}

/// `UIUtil.getControlKeyName`.
const CONTROL_KEY: &str = if cfg!(target_os = "macos") { "Command" } else { "Ctrl" };

impl Render for EditorGeneralPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.clone();
        let strips = settings.on_save.strip != StripSpaces::None;
        self.masks.update(cx, |field, cx| field.set_enabled(settings.soft_wraps, cx));
        self.strip.update(cx, |combo, cx| combo.set_enabled(strips, cx));
        self.wrap_indent.update(cx, |field, cx| field.set_enabled(settings.wrap_at_indent, cx));
        let label = |key: &str, cx: &mut Context<Self>| message(BUNDLE, key, cx);
        let combo = |combo: &Entity<ComboBox>, cx: &App| {
            Cell::combo(combo.clone(), combo.read(cx).preferred_width(window, cx)).searchable_items(super::appearance::items(combo, cx))
        };
        let number = |field: &Entity<TextField>, columns, enabled, cx: &App| {
            let width = field_width(columns, window, cx);
            Cell::field(IntTextField::new(field.clone(), width).enabled(enabled), width)
        };
        let masks = {
            let width = field_width(LARGE, window, cx);
            Cell::field(BorderedField::new(self.masks.clone(), width).enabled(settings.soft_wraps), width)
        };
        let drag_comment = label("checkbox.enable.drag.n.drop.functionality.in.editor.comment", cx).replace("{0}", CONTROL_KEY);
        let rich_comment = label("checkbox.enable.richcopy.comment", cx);
        let wraps = self
            .toggle(
                "checkbox.use.soft.wraps.at.editor",
                None,
                (settings.soft_wraps, true),
                |page, on, _| page.settings.soft_wraps = on,
                window,
                cx,
            )
            .gap(SMALL_GAP);
        // The comment starts where the field is drawn: gaps are between what components draw, without their padding.
        let masks_left = wraps.width - wraps.padding.left - wraps.padding.right + SMALL_GAP;

        let (zoomed, scrolling) = (RadioGroup::default(), RadioGroup::default());
        let mut rows = vec![
            Row::group(label("group.advanced.mouse.usages", cx)),
            Row::new(vec![self.toggle(
                WHEEL,
                None,
                (settings.wheel_zooms, true),
                |page, on, _| page.settings.wheel_zooms = on,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.toggle(
                    "radio.enable.ctrl.mousewheel.changes.font.size.current",
                    Some(&zoomed),
                    (!settings.wheel_zooms_all, settings.wheel_zooms),
                    |page, _, _| page.settings.wheel_zooms_all = false,
                    window,
                    cx,
                ),
                self.toggle(
                    "radio.enable.ctrl.mousewheel.changes.font.size.all",
                    Some(&zoomed),
                    (settings.wheel_zooms_all, settings.wheel_zooms),
                    |page, _, _| page.settings.wheel_zooms_all = true,
                    window,
                    cx,
                ),
            ])
            .indent(2),
            Row::new(vec![
                self.toggle(
                    "checkbox.enable.drag.n.drop.functionality.in.editor",
                    None,
                    (settings.drag_text, true),
                    |page, on, _| page.settings.drag_text = on,
                    window,
                    cx,
                )
                .gap(COMMENT_GAP),
                Cell::comment_right(&drag_comment, window, cx),
            ])
            .indent(1),
            Row::group(label("group.soft.wraps", cx)),
            Row::new(vec![wraps, masks]).indent(1),
            Row::comment_at(label("soft.wraps.file.masks.hint", cx), masks_left).indent(1),
            Row::new(vec![self.toggle(
                "checkbox.use.custom.soft.wraps.indent",
                None,
                (settings.wrap_at_indent, true),
                |page, on, _| page.settings.wrap_at_indent = on,
                window,
                cx,
            )])
            .indent(1),
            Row::labeled(
                label("label.use.custom.soft.wraps.indent", cx),
                vec![
                    number(&self.wrap_indent, 2, settings.wrap_at_indent, cx).gap(SMALL_GAP),
                    Cell::label_enabled(
                        label("label.use.custom.soft.wraps.indent.symbols.suffix", cx),
                        settings.wrap_at_indent,
                        window,
                        cx,
                    ),
                ],
            )
            .independent()
            .indent(2),
            Row::new(vec![self.toggle(
                "checkbox.show.softwraps.only.for.caret.line",
                None,
                (!settings.all_wrap_signs, true),
                |page, on, _| page.settings.all_wrap_signs = !on,
                window,
                cx,
            )])
            .indent(1),
            Row::group(label("group.virtual.space", cx)),
            Row::labeled(
                label("checkbox.allow.placement.of.caret.label", cx),
                vec![
                    self.toggle(
                        "checkbox.allow.placement.of.caret.after.end.of.line",
                        None,
                        (settings.virtual_space, true),
                        |page, on, _| page.settings.virtual_space = on,
                        window,
                        cx,
                    ),
                    self.toggle(
                        "checkbox.allow.placement.of.caret.inside.tabs",
                        None,
                        (settings.caret_inside_tabs, true),
                        |page, on, _| page.settings.caret_inside_tabs = on,
                        window,
                        cx,
                    ),
                ],
            )
            .independent()
            .indent(1),
            Row::new(vec![self.toggle(
                "checkbox.show.virtual.space.at.file.bottom",
                None,
                (settings.page_at_bottom, true),
                |page, on, _| page.settings.page_at_bottom = on,
                window,
                cx,
            )])
            .indent(1),
            Row::group(label("group.scroll.offset", cx)),
        ];
        rows.extend(
            OFFSETS
                .iter()
                .zip(&self.offsets)
                .map(|(key, field)| Row::labeled(message(BUNDLE, key, cx), vec![number(field, TINY, true, cx)]).indent(1)),
        );
        rows.push(Row::group(label("group.caret.movement", cx)));
        let stops = [
            ("label.word.move.caret.actions.behavior", &self.word_stops),
            ("label.word.move.caret.actions.behavior.at.line.break", &self.line_stops),
        ];
        // `AlignX.FILL`: both as wide as the wider one.
        let width = stops.iter().map(|(_, stops)| stops.read(cx).preferred_width(window, cx)).fold(0., f32::max);
        rows.extend(stops.map(|(key, stops)| {
            stops.update(cx, |stops, _| stops.set_width(width));
            let items = super::appearance::items(stops, cx);
            let cell = Cell::combo(stops.clone(), width).searchable_items(items);
            Row::labeled(message(BUNDLE, key, cx), vec![cell]).indent(1)
        }));
        rows.extend([
            Row::group(label("editor.options.scrolling", cx)),
            Row::new(vec![self.toggle(
                "checkbox.smooth.scrolling",
                None,
                (settings.smooth_scrolling, true),
                |page, on, _| page.settings.smooth_scrolling = on,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![Cell::label(label("editor.options.prefer.scrolling.editor.label", cx), window, cx).no_bottom_gap()])
                .bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP)
                .indent(1),
            Row::new(vec![self.toggle(
                "editor.options.prefer.scrolling.editor.canvas.to.keep.caret.line.centered",
                Some(&scrolling),
                (!settings.scrolling.refrain, true),
                |page, _, _| page.settings.scrolling.refrain = false,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.toggle(
                "editor.options.prefer.moving.caret.line.to.minimize.editor.scrolling",
                Some(&scrolling),
                (settings.scrolling.refrain, true),
                |page, _, _| page.settings.scrolling.refrain = true,
                window,
                cx,
            )])
            .indent(2),
            Row::group(label("group.richcopy", cx)),
            Row::new(vec![
                self.toggle(RICH_COPY, None, (settings.rich_copy, true), |page, on, _| page.settings.rich_copy = on, window, cx)
                    .gap(COMMENT_GAP),
                Cell::comment_right(&rich_comment, window, cx),
            ])
            .indent(1),
            Row::labeled(label("combobox.richcopy.color.scheme", cx), vec![combo(&self.copy_scheme, cx)]).independent().indent(1),
            Row::group(label("editor.options.save.files.group", cx)),
            Row::new(vec![
                self.toggle(
                    "combobox.strip.trailing.spaces.on.save",
                    None,
                    (strips, true),
                    |page, on, cx| {
                        let lines = STRIP[page.strip.read(cx).selected()].0;
                        page.settings.on_save.strip = if on { lines } else { StripSpaces::None };
                    },
                    window,
                    cx,
                )
                .gap(SMALL_GAP),
                combo(&self.strip, cx),
            ])
            .indent(1),
            Row::new(vec![self.toggle(
                "editor.settings.keep.trailing.spaces.on.caret.line",
                None,
                (settings.on_save.keep_spaces_on_caret_line, strips),
                |page, on, _| page.settings.on_save.keep_spaces_on_caret_line = on,
                window,
                cx,
            )])
            .bottom_gap(SMALL_ROW_GAP)
            .indent(2),
            Row::new(vec![self.toggle(
                "editor.options.remove.trailing.blank.lines",
                None,
                (settings.on_save.remove_blank_lines, true),
                |page, on, _| page.settings.on_save.remove_blank_lines = on,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.toggle(
                "editor.options.line.feed",
                None,
                (settings.on_save.ensure_line_break, true),
                |page, on, _| page.settings.on_save.ensure_line_break = on,
                window,
                cx,
            )])
            .indent(1),
        ]);
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    const KEYS: &[&str] = &[
        "group.advanced.mouse.usages",
        WHEEL,
        "radio.enable.ctrl.mousewheel.changes.font.size.current",
        "radio.enable.ctrl.mousewheel.changes.font.size.all",
        "checkbox.enable.drag.n.drop.functionality.in.editor",
        "group.soft.wraps",
        "checkbox.use.soft.wraps.at.editor",
        "soft.wraps.file.masks.hint",
        "checkbox.use.custom.soft.wraps.indent",
        "label.use.custom.soft.wraps.indent",
        "checkbox.show.softwraps.only.for.caret.line",
        "group.virtual.space",
        "checkbox.allow.placement.of.caret.label",
        "checkbox.allow.placement.of.caret.after.end.of.line",
        "checkbox.allow.placement.of.caret.inside.tabs",
        "checkbox.show.virtual.space.at.file.bottom",
        "group.scroll.offset",
        "group.caret.movement",
        "label.word.move.caret.actions.behavior",
        "label.word.move.caret.actions.behavior.at.line.break",
        "editor.options.scrolling",
        "checkbox.smooth.scrolling",
        "editor.options.prefer.scrolling.editor.label",
        "editor.options.prefer.scrolling.editor.canvas.to.keep.caret.line.centered",
        "editor.options.prefer.moving.caret.line.to.minimize.editor.scrolling",
        "group.richcopy",
        "checkbox.enable.richcopy.comment",
        "combobox.richcopy.color.scheme",
        "editor.options.save.files.group",
        "combobox.strip.trailing.spaces.on.save",
        "editor.settings.keep.trailing.spaces.on.caret.line",
        "editor.options.remove.trailing.blank.lines",
        "editor.options.line.feed",
    ];
    let stops = WORD_STOPS.iter().chain(&LINE_STOPS).map(|(_, key, _)| *key);
    let keys: Vec<_> = KEYS.iter().copied().chain(OFFSETS).chain(stops).chain(STRIP.map(|(_, key)| key)).collect();
    let mut hits: Vec<_> = keys.into_iter().map(|key| message(BUNDLE, key, cx)).collect();
    hits.push(rich_copy(cx));
    hits
}
