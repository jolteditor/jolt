// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/config/ActionUsagePanel.java
// - platform/platform-api/src/com/intellij/util/ui/RangeBlinker.kt

//! Code that shows what something in the settings does, with places that blink.

use std::ops::Range;

use jolt_util::machine_path::MachinePath;

use super::*;
use crate::postfix::Example;

/// `settings.setRightMargin(60)`.
pub(super) const RIGHT_MARGIN: usize = 60;
/// `RangeBlinker.startBlinking`'s delay.
const BLINK: Duration = Duration::from_millis(400);

/// `RangeBlinker`: places that show and hide in turns.
#[derive(Default)]
pub(super) struct Blinker {
    places: Vec<Range<usize>>,
    is_shown: bool,
    _task: Option<gpui::Task<()>>,
}

impl Editor {
    /// `ActionUsagePanel`.
    pub fn usage_example(example: &Example, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut document = Document::from_text(&example.text);
        document.set_language(MachinePath::new(&example.name));
        let mut editor = Self::new(Arc::new(document), window, cx);
        editor.set_kind(EditorKind::Example, cx);
        editor.set_viewer(true, cx);
        editor.hide_line_markers(cx);
        // An empty place shows nothing.
        let places: Vec<_> = example.spots.iter().filter(|spot| !spot.is_empty()).cloned().collect();
        if !places.is_empty() {
            editor.blink(places, None, cx);
        }
        editor
    }

    /// Shows `places` and hides them in turns, as many as `turns` or for good (`RangeBlinker.startBlinking`).
    pub(super) fn blink(&mut self, places: Vec<Range<usize>>, turns: Option<usize>, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            let mut done = 0;
            while turns.is_none_or(|turns| done < turns) {
                cx.background_executor().timer(BLINK).await;
                let blinked = this.update(cx, |this, cx| {
                    this.blinker.is_shown = !this.blinker.is_shown;
                    cx.notify();
                });
                if blinked.is_err() {
                    break;
                }
                done += 1;
            }
        });
        self.blinker = Blinker { places, is_shown: true, _task: Some(task) };
    }

    pub(super) fn blinker_shows(&self) -> bool {
        self.blinker.is_shown
    }

    /// The places that show now.
    pub(super) fn blinking(&self) -> &[Range<usize>] {
        if self.blinker.is_shown { &self.blinker.places } else { &[] }
    }

    /// The size that shows all of it, without the scroll bar.
    pub fn whole_size(&self, cx: &App) -> gpui::Size<f32> {
        let height = self.document.line_count() as f32 * f32::from(self.metrics(cx).line_height_px());
        size(self.gutter(cx).width + excerpt::Excerpt::text_width(&self.document, 0., cx), height)
    }
}
