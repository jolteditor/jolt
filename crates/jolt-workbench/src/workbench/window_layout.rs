// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerImpl.kt (setLayout)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerState.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/DesktopLayout.kt

//! Where the tool windows are, which of them show and how large they are: saved with the project,
//! and put back as a whole.

use serde_json::{Value, json};

use super::*;
use crate::tool_window::DEFAULT_WEIGHT;

/// `DesktopLayout`: the tool windows in the order of their stripe buttons, and the parts of the
/// frame the docked areas take (left, right, bottom).
#[derive(Clone)]
pub(super) struct WindowLayout {
    pub windows: Vec<ToolWindowInfo>,
    pub weights: [f32; 3],
}

/// A tool window as a layout is saved.
fn to_row(tool: &ToolWindowInfo) -> Value {
    let floating_bounds =
        tool.floating_bounds.map(|b| [f32::from(b.origin.x), b.origin.y.into(), b.size.width.into(), b.size.height.into()]);
    json!([
        tool.id,
        format!("{:?}", tool.anchor),
        tool.split,
        tool.visible,
        tool.on_stripe,
        tool.floating,
        floating_bounds,
        tool.weight,
        tool.side_weight,
    ])
}

impl WindowLayout {
    pub fn to_json(&self) -> Value {
        json!({ "weights": self.weights, "windows": self.windows.iter().map(to_row).collect::<Vec<_>>() })
    }

    /// The layout saved as `data`, over `base` for what it doesn't say.
    pub fn from_json(data: &Value, base: WindowLayout) -> Self {
        let mut layout = base;
        if let Ok(weights) = serde_json::from_value::<[f32; 3]>(data["weights"].clone())
            && weights.iter().all(|weight| (0.0..=1.0).contains(weight))
        {
            layout.weights = weights;
        }
        if let Some(rows) = data["windows"].as_array() {
            for row in rows {
                let Some(tool) = layout.windows.iter_mut().find(|tool| row[0] == tool.id) else { continue };
                tool.anchor = match row[1].as_str() {
                    Some("Bottom") => Anchor::Bottom,
                    Some("Right") => Anchor::Right,
                    _ => Anchor::Left,
                };
                tool.split = row[2] == true;
                tool.visible = row[3] == true;
                tool.on_stripe = row[4] == true;
                tool.floating = row[5] == true;
                tool.floating_bounds = serde_json::from_value::<[f32; 4]>(row[6].clone())
                    .ok()
                    .map(|[x, y, w, h]| gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h))));
                // Without a weight, from before each had its own, it takes its area's.
                let weight = |value: &Value| value.as_f64().map(|weight| weight.clamp(0., 1.) as f32);
                tool.weight = weight(&row[7]).unwrap_or(layout.weights[tool.anchor as usize]);
                tool.side_weight = weight(&row[8]).unwrap_or(tool.side_weight);
            }
            // `WindowInfo.order`: the stripes' order as saved, those it doesn't list after.
            let position = |id: &str| rows.iter().position(|row| row[0] == id).unwrap_or(usize::MAX);
            layout.windows.sort_by_key(|tool| position(tool.id));
        }
        layout
    }

    /// `getFactoryDefaultLayoutCopy`: the layout that comes with the app, which doesn't have the tool windows that get a
    /// stripe button only as they show.
    fn factory_default() -> Self {
        let windows = layout::default_layout().into_iter().filter(|tool| tool.on_stripe).collect();
        Self { windows, weights: [DEFAULT_WEIGHT; 3] }
    }

    /// `getLayoutCopy`: a layout saved under a name, with the tool windows it lists.
    pub fn named(saved: Option<&Value>) -> Self {
        let Some(saved) = saved else { return Self::factory_default() };
        let base = Self { windows: layout::default_layout(), weights: [DEFAULT_WEIGHT; 3] };
        let mut layout = Self::from_json(saved, base);
        let rows = saved["windows"].as_array().map(Vec::as_slice).unwrap_or_default();
        layout.windows.retain(|tool| rows.iter().any(|row| row[0] == tool.id));
        layout
    }

    /// The layout with those of `tools` it doesn't list: as in the layout that comes with the app, or if that doesn't have
    /// one either, hidden and off the stripes.
    fn completed(mut self, tools: &[ToolWindowInfo]) -> Self {
        let factory_default = Self::factory_default().windows;
        for tool in tools {
            if !self.windows.iter().any(|listed| listed.id == tool.id) {
                let hidden = || ToolWindowInfo { visible: false, on_stripe: false, ..tool.clone() };
                self.windows.push(factory_default.iter().find(|default| default.id == tool.id).cloned().unwrap_or_else(hidden));
            }
        }
        self
    }
}

impl Workbench {
    /// `ToolWindowManagerImpl.getLayout`.
    pub(super) fn window_layout(&self) -> WindowLayout {
        WindowLayout { windows: self.tool_windows.clone(), weights: self.docked.weights }
    }

    /// Whether it is about the scratch files rather than a project.
    pub(super) fn is_scratch(&self) -> bool {
        self.toolbar.subject == ToolbarSubject::Scratch
    }

    /// The layout a project opens with (`setLayoutOnInit`), its docked tool windows shown.
    pub(super) fn start_with_layout(&mut self, layout: WindowLayout, window: &Window, cx: &App) {
        self.docked.weights = layout.weights;
        self.tool_windows = layout.completed(&self.tool_windows).windows;
        if self.is_scratch() {
            take_off_git(&mut self.tool_windows);
        }
        let is_shown = |tool: &&mut ToolWindowInfo| tool.visible && !tool.floating;
        let mut shown = Vec::new();
        for tool in self.tool_windows.iter_mut().filter(is_shown) {
            tool.visible = false;
            // Some aren't available before they have a tab, whether they were shown or not.
            if !layout::needs_tab(tool.id) {
                shown.push(tool.id);
            }
        }
        for id in shown {
            self.show_docked(id, window, cx);
        }
    }

    /// `setLayout`: every tool window goes where it is in `layout` and shows as it does there, and
    /// the focus goes to the editor.
    pub(super) fn set_window_layout(&mut self, layout: WindowLayout, window: &mut Window, cx: &mut Context<Self>) {
        let weights = layout.weights;
        self.docked.weights = weights;
        self.docked.rescale(factor());
        self.maximized = None;
        let mut new = layout.completed(&self.tool_windows).windows;
        if self.is_scratch() {
            take_off_git(&mut new);
        }
        for tool in &mut new {
            // "if it can't be shown, don't consider it visible".
            tool.visible &= self.has_window(tool, cx);
        }
        let old = std::mem::take(&mut self.tool_windows);
        self.tool_windows = new.iter().filter_map(|tool| old.iter().find(|old| old.id == tool.id).cloned()).collect();
        let changes: Vec<_> = new
            .into_iter()
            .filter_map(|new| Some((old.iter().find(|old| old.id == new.id)?.clone(), new)))
            .filter(|(old, new)| to_row(old) != to_row(new))
            .collect();
        // "PASS 1: show/hide/dock/undock/rearrange": first those that hide or go elsewhere...
        let stays = |old: &ToolWindowInfo, new: &ToolWindowInfo| {
            new.visible && (old.anchor, old.split, old.floating) == (new.anchor, new.split, new.floating)
        };
        let mut resized = Vec::new();
        for (old, new) in changes.iter().filter(|(old, new)| old.visible && !stays(old, new)) {
            if old.floating {
                self.close_floating(new.id, cx);
            } else {
                resized.extend(self.docked_beside(old));
            }
            self.remove_docked(new.id, window);
        }
        for (_, new) in &changes {
            let Some(tool) = self.tool_windows.iter_mut().find(|tool| tool.id == new.id) else { continue };
            // `removeDecorator` leaves the one that shared the area the size it has.
            let weight = if resized.contains(&new.id) { tool.weight } else { new.weight };
            *tool = ToolWindowInfo { visible: tool.visible, weight, ..new.clone() };
        }
        // ... then those that show.
        for (_, new) in changes.iter().filter(|(_, new)| new.visible) {
            self.make_visible(new.id, window, cx);
        }
        // "PASS 2: adjust sizes".
        let how = docked_areas::Arrangement::get(cx);
        let changed: Vec<_> = changes
            .iter()
            .filter_map(|(old, new)| Some((old, self.tool_windows.iter().find(|tool| tool.id == new.id)?.clone())))
            .filter(|(_, new)| new.visible && !new.floating)
            .collect();
        for (old, new) in &changed {
            if old.weight != new.weight {
                let other = changed.iter().find(|(_, other)| other.id != new.id && other.anchor == new.anchor);
                let other = other.filter(|_| how.is_side_by_side(new.anchor)).map_or(0., |(_, other)| other.weight);
                self.docked.set_weight(new.anchor, new.weight + other, window.viewport_size());
            }
            if old.side_weight != new.side_weight && self.docked_beside(new).is_some() {
                self.docked.set_side_weight(new.anchor, new.split, new.side_weight);
            }
        }
        self.start_shown_terminal(window, cx);
        self.activate_editor(window, cx);
        cx.notify();
    }

    /// `ToolWindow.isAvailable`.
    pub(super) fn has_window(&self, tool: &ToolWindowInfo, cx: &App) -> bool {
        match tool.id {
            layout::FIND => !self.usage_views.read(cx).contents().tabs.is_empty(),
            layout::HIERARCHY => !self.hierarchy_views.read(cx).contents().tabs.is_empty(),
            layout::CHANGES => !self.changes_window.read(cx).contents().tabs.is_empty(),
            layout::REPOSITORIES => !self.repository_browsers.read(cx).contents().tabs.is_empty(),
            _ => !(self.is_scratch() && is_about_git(tool.id)),
        }
    }
}

/// Whether a tool window has nothing to show for the scratch files, which are in no repository.
fn is_about_git(id: &str) -> bool {
    matches!(id, "Commit" | VCS_TOOL_WINDOW)
}

fn take_off_git(tools: &mut [ToolWindowInfo]) {
    for tool in tools.iter_mut().filter(|tool| is_about_git(tool.id)) {
        (tool.visible, tool.on_stripe) = (false, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_is_read_back_as_it_was_saved() {
        let mut layout = WindowLayout { windows: layout::default_layout(), weights: [0.2, 0.3, 0.4] };
        layout.windows.rotate_left(3);
        layout.windows[0].visible = true;
        layout.windows[1].anchor = Anchor::Right;
        layout.windows[1].split = true;
        layout.windows[2].floating = true;
        layout.windows[3].weight = 0.4;
        layout.windows[3].side_weight = 0.7;
        let saved = layout.to_json();
        let read = WindowLayout::from_json(&saved, WindowLayout { windows: layout::default_layout(), weights: [0.25; 3] });
        assert_eq!(read.to_json(), saved);
    }

    #[test]
    fn tool_windows_a_layout_does_not_list_go_last() {
        let saved = json!({ "windows": [["Structure", "Right", false, true, true, false, null]] });
        let read = WindowLayout::from_json(&saved, WindowLayout { windows: layout::default_layout(), weights: [0.25; 3] });
        assert_eq!(read.windows[0].id, layout::STRUCTURE);
        assert!(read.windows[0].visible && read.windows[0].anchor == Anchor::Right);
        assert_eq!(read.windows[1].id, layout::PROJECT);
        // Saved without a size of its own, it takes its area's.
        assert_eq!(read.windows[0].weight, 0.25);
    }

    #[test]
    fn a_named_layout_hides_what_it_does_not_list() {
        let saved = json!({ "windows": [["Structure", "Right", false, true, true, false, null, 0.2, 0.5]] });
        let tools = layout::default_layout();
        let completed = WindowLayout::named(Some(&saved)).completed(&tools);
        assert_eq!(completed.windows.len(), tools.len());
        let shown: Vec<_> = completed.windows.iter().filter(|tool| tool.visible).map(|tool| tool.id).collect();
        // The Project tool window is as in the layout that comes with the app.
        assert_eq!(shown, [layout::STRUCTURE, layout::PROJECT]);
        assert!(completed.windows.iter().any(|tool| tool.id == layout::FIND && !tool.on_stripe));
    }
}
