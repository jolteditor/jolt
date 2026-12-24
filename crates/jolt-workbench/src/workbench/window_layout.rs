// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerImpl.kt (setLayout)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerState.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/DesktopLayout.kt

//! Where the tool windows are, which of them show and how large they are: saved with the project,
//! and put back as a whole.

use serde_json::{Value, json};

use super::*;

/// `DesktopLayout`: the tool windows in the order of their stripe buttons, and the parts of the
/// frame the docked areas take (left, right, bottom).
#[derive(Clone)]
pub(super) struct WindowLayout {
    pub windows: Vec<ToolWindowInfo>,
    pub weights: [f32; 3],
}

impl WindowLayout {
    pub fn to_json(&self) -> Value {
        let windows: Vec<_> = self
            .windows
            .iter()
            .map(|tool| {
                let floating_bounds =
                    tool.floating_bounds.map(|b| [f32::from(b.origin.x), b.origin.y.into(), b.size.width.into(), b.size.height.into()]);
                json!([tool.id, format!("{:?}", tool.anchor), tool.split, tool.visible, tool.on_stripe, tool.floating, floating_bounds])
            })
            .collect();
        json!({ "weights": self.weights, "windows": windows })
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
            }
            // `WindowInfo.order`: the stripes' order as saved, those it doesn't list after.
            let position = |id: &str| rows.iter().position(|row| row[0] == id).unwrap_or(usize::MAX);
            layout.windows.sort_by_key(|tool| position(tool.id));
        }
        layout
    }
}

impl Workbench {
    /// `ToolWindowManagerImpl.getLayout`.
    pub(super) fn window_layout(&self) -> WindowLayout {
        WindowLayout { windows: self.tool_windows.clone(), weights: [self.left_weight, self.right_weight, self.bottom_weight] }
    }

    /// `setLayout`: every tool window goes where it is in `layout` and shows as it does there, and
    /// the focus goes to the editor.
    pub(super) fn set_window_layout(&mut self, layout: WindowLayout, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<_> = self.tool_windows.iter().filter(|tool| tool.visible).map(|tool| (tool.id, tool.floating)).collect();
        [self.left_weight, self.right_weight, self.bottom_weight] = layout.weights;
        self.maximized = None;
        self.tool_windows = layout.windows;
        // The areas already open take the layout's sizes too ("PASS 2: adjust sizes").
        let viewport = window.viewport_size();
        self.left_width = (viewport.width * self.left_weight).floor();
        self.right_width = (viewport.width * self.right_weight).floor();
        self.bottom_height = (viewport.height * self.bottom_weight).floor();
        let mut to_show = Vec::new();
        for tool in &mut self.tool_windows {
            let was = shown.iter().find(|(id, _)| *id == tool.id).map(|(_, floating)| *floating);
            // One that was shown the same way stays; another shows below, once the rest is hidden.
            if tool.visible && was != Some(tool.floating) {
                tool.visible = false;
                to_show.push(tool.id);
            }
        }
        for (id, _) in shown.iter().filter(|(_, floating)| *floating) {
            if self.tool_windows.iter().any(|tool| tool.id == *id && !(tool.visible && tool.floating)) {
                self.close_floating(id, cx);
            }
        }
        for id in to_show {
            // "if it can't be shown, don't consider it visible".
            if self.tool_windows.iter().any(|tool| tool.id == id && self.has_window(tool, cx)) {
                self.make_visible(id, window, cx);
            }
        }
        self.editors.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// `ToolWindow.isAvailable`: these two aren't before they have a tab.
    pub(super) fn has_window(&self, tool: &ToolWindowInfo, cx: &App) -> bool {
        self.available(tool)
            && match tool.id {
                layout::FIND => !self.usage_views.read(cx).contents().tabs.is_empty(),
                layout::HIERARCHY => !self.hierarchy_views.read(cx).contents().tabs.is_empty(),
                _ => true,
            }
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
    }
}
