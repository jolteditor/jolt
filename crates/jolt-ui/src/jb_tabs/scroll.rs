// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/ScrollableSingleRowLayout.java

//! How far tabs are scrolled, and when the selected one comes into view by itself.

use gpui::{Context, Pixels, ScrollHandle, Task, point, px};

use super::layout::{RELAYOUT_DELAY, ScrollModel, TabsLayout};

/// What `JBTabsImpl` keeps of the pointer and the scroll bar for its tabs.
#[derive(Default)]
pub struct TabsScroll {
    /// `isMouseInsideTabsArea`: the pointer keeps the tabs where they are.
    pub inside: bool,
    /// `EditorTabs.isActive`.
    pub active: bool,
    /// How far the last layout was scrolled.
    pub offset: f32,
    pub model: ScrollModel,
    /// Whether the bar's thumb was being dragged then.
    adjusting: bool,
    /// `ScrollBarActivityTracker.isRecentlyActive`, until its alarm.
    recent: bool,
    alarm: Option<Task<()>>,
}

impl TabsScroll {
    /// `mouseEntered`: the pointer came over the tabs.
    pub fn enter(&mut self) {
        if !self.inside {
            (self.inside, self.alarm) = (true, None);
        }
    }

    pub fn is_adjusting(&self) -> bool {
        self.adjusting
    }

    /// `setRecentlyActive`: the labels stay where they were scrolled to for a while. `get` finds these tabs again.
    pub fn set_recently_active<V: 'static>(&mut self, get: impl Fn(&mut V) -> Option<&mut Self> + 'static, cx: &mut Context<V>) {
        self.recent = true;
        self.alarm = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(RELAYOUT_DELAY).await;
            let _ = view.update(cx, |view, cx| {
                if let Some(scroll) = get(view) {
                    scroll.recent = false;
                    cx.notify();
                }
            });
        }));
    }

    /// `ScrollableSingleRowLayout.recomputeToLayout`: how far the labels are scrolled now, to the selected one unless the pointer is
    /// over them or they were scrolled by hand a moment ago.
    pub fn update<V: 'static>(
        &mut self,
        layout: &TabsLayout,
        selected: Option<usize>,
        (active, is_adjusting): (bool, bool),
        handle: &ScrollHandle,
        get: impl Fn(&mut V) -> Option<&mut Self> + 'static,
        cx: &mut Context<V>,
    ) -> f32 {
        let current = -f32::from(if layout.vertical() { handle.offset().y } else { handle.offset().x });
        // `EditorTabs.checkActive`.
        if self.active != active {
            (self.active, self.recent, self.alarm) = (active, false, None);
        }
        // `updateTabsOffsetFromScrollBar`.
        if !is_adjusting && (current != self.offset || self.adjusting) {
            self.set_recently_active(get, cx);
        }
        self.adjusting = is_adjusting;
        let mut offset = current.clamp(0., if is_adjusting { layout.most() } else { layout.layout_most() });
        if !self.inside
            && !self.recent
            && !is_adjusting
            && let Some(selected) = selected
        {
            offset = layout.scrolled_to(selected, offset);
        }
        if is_adjusting {
            self.model.value = offset;
        } else {
            offset = self.model.update(layout, offset);
        }
        self.offset = offset;
        if offset != current {
            let along: Pixels = px(-offset);
            handle.set_offset(if layout.vertical() { point(px(0.), along) } else { point(along, px(0.)) });
        }
        offset
    }
}
