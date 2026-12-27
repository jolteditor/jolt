// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt
// (WidgetSorter).

//! The order of a status bar's widgets, once some were dragged to another place.

use std::collections::BTreeMap;

/// The widgets with a place of their own, by the ids of their factories (`WidgetSorter`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct WidgetOrder(pub BTreeMap<String, usize>);

impl WidgetOrder {
    /// `applyCustomOrder`: moves the widgets with a place of their own there, from the first place to the last.
    pub fn apply(&self, sorted: &mut Vec<&'static str>) {
        let mut moves: Vec<_> = self.0.iter().collect();
        moves.sort_by_key(|(_, place)| **place);
        for (id, place) in moves {
            if let Some(from) = sorted.iter().position(|widget| widget == id) {
                let widget = sorted.remove(from);
                sorted.insert((*place).min(sorted.len()), widget);
            }
        }
    }

    /// `reorderToIndex`: moves `widget` to the place `index` of the `current` ones without it. Those that already have a place of their
    /// own keep the one they get by that.
    pub fn move_to(&mut self, widget: &str, index: usize, current: &[&'static str]) {
        let Some(from) = current.iter().position(|id| *id == widget) else { return };
        let mut order = current.to_vec();
        let moved = order.remove(from);
        order.insert(index.min(order.len()), moved);
        for (place, id) in order.into_iter().enumerate() {
            if id == widget || self.0.contains_key(id) {
                self.0.insert(id.to_owned(), place);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDGETS: [&str; 5] = ["Position", "LineSeparator", "Encoding", "Indent", "ReadOnly"];

    fn sorted(order: &WidgetOrder, widgets: &[&'static str]) -> Vec<&'static str> {
        let mut sorted = widgets.to_vec();
        order.apply(&mut sorted);
        sorted
    }

    #[test]
    fn a_moved_widget_keeps_its_place() {
        let mut order = WidgetOrder::default();
        assert_eq!(sorted(&order, &WIDGETS), WIDGETS);
        order.move_to("Encoding", 4, &WIDGETS);
        assert_eq!(order.0, BTreeMap::from([("Encoding".to_owned(), 4)]));
        let last = sorted(&order, &WIDGETS);
        assert_eq!(last, ["Position", "LineSeparator", "Indent", "ReadOnly", "Encoding"]);
        // The first one moved shifts with the next one.
        order.move_to("ReadOnly", 0, &last);
        assert_eq!(sorted(&order, &WIDGETS), ["ReadOnly", "Position", "LineSeparator", "Indent", "Encoding"]);
        order.move_to("Encoding", 1, &sorted(&order, &WIDGETS));
        assert_eq!(sorted(&order, &WIDGETS), ["ReadOnly", "Encoding", "Position", "LineSeparator", "Indent"]);
    }

    #[test]
    fn a_place_past_the_end_is_the_last_one() {
        let mut order = WidgetOrder::default();
        order.move_to("Position", 9, &WIDGETS);
        assert_eq!(sorted(&order, &WIDGETS).last(), Some(&"Position"));
        // With fewer widgets turned on as well.
        assert_eq!(sorted(&order, &WIDGETS[..3]), ["LineSeparator", "Encoding", "Position"]);
        // One that isn't there changes nothing.
        let before = order.clone();
        order.move_to("Memory", 0, &WIDGETS);
        assert_eq!(order, before);
    }
}
