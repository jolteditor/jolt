// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/editor/fonts/FontFamilyCombo.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FontFamily.java
// - platform/platform-impl/src/com/intellij/ui/FontComboBox.java
// - platform/platform-impl/src/com/intellij/ui/FontInfoRendererBuilder.kt
// - platform/util/ui/src/com/intellij/util/ui/FontInfo.java

//! The installed font families as the settings' font lists show them: the monospaced ones, then the others, each under its
//! title and drawn in its own font.

use std::rc::Rc;

use gpui::{App, Context, Global, SharedString, px};
use jolt_ui::combo_box::ComboBox;

use crate::text::message;

const APPLICATION: &str = "messages.ApplicationBundle";

/// The size `FontInfo` compares characters at (`SIZE_FOR_MONOSPACED_CHECK`).
const CHECK_SIZE: f32 = 100.;
/// The one `FontFamily` does (`EditorFontsConstants.getDefaultEditorFontSize`).
const EDITOR_FONT_SIZE: f32 = 12.;

/// The lists, which tell monospaced families from the others and sort them by rules of their own.
#[derive(Clone, Copy, PartialEq)]
pub enum FontList {
    /// The editor fonts' `FontFamilyCombo`.
    Editor,
    /// The interface font's `FontComboBox`.
    Interface,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontFamily {
    pub name: SharedString,
    /// Whether a space is as wide as an "M" (`FontFamily.isMonospaced`).
    editor_monospaced: bool,
    /// Whether a few letters are as wide as a space in every style (`FontInfo.isMonospacedWithStyles`).
    interface_monospaced: bool,
    /// Whether the font has the characters of its own name (`Font.canDisplayUpTo`).
    pub draws_name: bool,
}

impl FontFamily {
    fn is_monospaced(&self, list: FontList) -> bool {
        match list {
            FontList::Editor => self.editor_monospaced,
            FontList::Interface => self.interface_monospaced,
        }
    }
}

/// The families found, as looking into every font takes a while (`FontFamilyService`).
struct Installed(Rc<Vec<FontFamily>>);

impl Global for Installed {}

/// The installed families.
fn installed(cx: &mut App) -> Rc<Vec<FontFamily>> {
    if let Some(installed) = cx.try_global::<Installed>() {
        return installed.0.clone();
    }
    let text_system = cx.text_system().clone();
    let mut names = text_system.all_font_names();
    // The system's own families, which it hides from the lists.
    names.retain(|name| !name.starts_with('.'));
    let mut families: Vec<FontFamily> = names
        .into_iter()
        .filter_map(|name| {
            let id = text_system.resolve_font(&gpui::font(name.clone()));
            // gpui draws the text of a family it can't load, such as one without an "m", in another font.
            text_system.get_font_for_id(id).filter(|font| font.family == name)?;
            let width = |id, size, letter| text_system.advance(id, px(size), letter).ok().map(|size| f32::from(size.width).round());
            let space = width(id, CHECK_SIZE, ' ').filter(|width| *width > 0.);
            let plain = gpui::font(name.clone());
            let interface_monospaced = space.is_some()
                && [plain.clone(), plain.clone().bold(), plain.clone().italic(), plain.bold().italic()].iter().all(|font| {
                    let id = text_system.resolve_font(font);
                    [' ', 'l', 'W'].iter().all(|letter| width(id, CHECK_SIZE, *letter) == space)
                });
            let editor_space = width(id, EDITOR_FONT_SIZE, ' ');
            Some(FontFamily {
                editor_monospaced: editor_space.is_some() && editor_space == width(id, EDITOR_FONT_SIZE, 'M'),
                interface_monospaced,
                draws_name: name.chars().all(|letter| width(id, CHECK_SIZE, letter).is_some()),
                name: name.into(),
            })
        })
        .collect();
    families.sort_by(|one, other| one.name.cmp(&other.name));
    families.dedup();
    let families = Rc::new(families);
    cx.set_global(Installed(families.clone()));
    families
}

/// The families an item each, `selected` first where it isn't installed, then the monospaced ones. A list whose font must show
/// Latin text leaves out the families that can't draw their own names.
pub fn names(list: FontList, selected: Option<&SharedString>, all: bool, cx: &mut App) -> Vec<SharedString> {
    let mut installed = installed(cx).to_vec();
    match list {
        // `FontFamilyCombo.MyFontItemComparator`.
        FontList::Editor => installed.sort_by_key(|family| !family.is_monospaced(list)),
        // `FontInfo.FontInfoComparator`.
        FontList::Interface => installed.sort_by_cached_key(|family| (!family.is_monospaced(list), family.name.to_lowercase())),
    }
    let missing = selected.filter(|selected| !installed.iter().any(|family| family.name == **selected));
    missing
        .cloned()
        .into_iter()
        .chain(installed.iter().filter(|family| all || family.draws_name).map(|family| family.name.clone()))
        .collect()
}

/// `FontFamilyCombo.ITEM_WIDTH`.
pub const ITEM_WIDTH: f32 = 230.;
/// The icon beside its item while the families are collected (`AnimatedIcon.Default`).
pub const PROGRESS_ICON: f32 = 16.;

/// Makes it a `FontFamilyCombo`, whose items have the padding of a `GroupedComboBoxRenderer`.
pub fn set_up_family_combo(combo: &mut ComboBox, items: &[SharedString], item_width: f32, cx: &mut Context<ComboBox>) {
    combo.set_grouped_renderer(item_width);
    set_up_list(combo, FontList::Editor, items, cx);
}

/// Has the list of a combo box of families draw each in its own font, under "Monospaced" and "Proportional" (`FontComboBox`).
pub fn set_up_list(combo: &mut ComboBox, list: FontList, items: &[SharedString], cx: &mut Context<ComboBox>) {
    let installed = installed(cx);
    let found: Vec<Option<&FontFamily>> = items.iter().map(|item| installed.iter().find(|family| family.name == *item)).collect();
    let first = |monospaced: bool| found.iter().position(|family| family.is_some_and(|family| family.is_monospaced(list) == monospaced));
    let titles = [(first(true), "settings.editor.font.monospaced"), (first(false), "settings.editor.font.proportional")];
    combo.set_separators(titles.into_iter().filter_map(|(index, key)| Some((index?, message(APPLICATION, key, cx)))).collect());
    // An item without a font of its own shows its name in the list's.
    combo.set_families(
        found
            .iter()
            .zip(items)
            .map(|(family, item)| Some(item.clone()).filter(|_| family.is_some_and(|family| family.draws_name)))
            .collect(),
    );
    combo.set_list_popup();
}
