// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/ide-core/src/com/intellij/ui/SpinningProgressIcon.kt
// - platform/ide-core/src/com/intellij/ui/AnimatedIcon.java (Default and Big)
// - platform/platform-api/src/com/intellij/util/ui/AsyncProcessIcon.java (at rest, and in a component's corner)

//! The spinning progress icon (`AnimatedIcon.Default`, and `Big` twice as large): eight bars around a circle, their
//! opacities going round.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Pixels, Render, SharedString, Task, Window};

use crate::ActiveTheme;

const BARS: [&str; 8] = [
    r#"x="7" y="1" width="2" height="4" rx="1""#,
    r#"x="2.34961" y="3.76416" width="2" height="4" rx="1" transform="rotate(-45 2.34961 3.76416)""#,
    r#"x="1" y="7" width="4" height="2" rx="1""#,
    r#"x="5.17871" y="9.40991" width="2" height="4" rx="1" transform="rotate(45 5.17871 9.40991)""#,
    r#"x="7" y="11" width="2" height="4" rx="1""#,
    r#"x="9.41016" y="10.8242" width="2" height="4" rx="1" transform="rotate(-45 9.41016 10.8242)""#,
    r#"x="11" y="7" width="4" height="2" rx="1""#,
    r#"x="12.2383" y="2.3501" width="2" height="4" rx="1" transform="rotate(45 12.2383 2.3501)""#,
];
/// `bigSpinningProgressIcon`'s.
const BIG_BARS: [&str; 8] = [
    r#"x="14" y="2" width="4" height="8" rx="2""#,
    r#"x="4.69922" y="7.52832" width="4" height="8" rx="2" transform="rotate(-45 4.69922 7.52832)""#,
    r#"x="2" y="14" width="8" height="4" rx="2""#,
    r#"x="10.35742" y="18.81982" width="4" height="8" rx="2" transform="rotate(45 10.35742 18.81982)""#,
    r#"x="14" y="22" width="4" height="8" rx="2""#,
    r#"x="18.82031" y="21.6484" width="4" height="8" rx="2" transform="rotate(-45 18.82031 21.6484)""#,
    r#"x="22" y="14" width="8" height="4" rx="2""#,
    r#"x="24.47656" y="4.7002" width="4" height="8" rx="2" transform="rotate(45 24.47656 4.7002)""#,
];
const OPACITIES: [f32; 8] = [1.0, 0.93, 0.78, 0.69, 0.62, 0.48, 0.38, 0.3];

/// The icon path a frame is drawn under (`icon`).
const PATH_PREFIX: &str = "spinning-progress/";
const BIG_PATH_PREFIX: &str = "big-spinning-progress/";

/// The SVG of the frame an icon path names, if it names one, in `ProgressIcon.color`.
pub(crate) fn frame_svg(path: &str, theme: &crate::Theme) -> Option<String> {
    let (frame, bars, size) = match path.strip_prefix(BIG_PATH_PREFIX) {
        Some(frame) => (frame, BIG_BARS, 32),
        None => (path.strip_prefix(PATH_PREFIX)?, BARS, 16),
    };
    let frame: usize = frame.parse().ok()?;
    let color = theme.color_or("ProgressIcon.color", if theme.is_dark() { 0x6F737A } else { 0xA8ADBD }).to_rgb();
    let hex = |channel: f32| (channel * 255.).round() as u8;
    let fill = format!("#{:02x}{:02x}{:02x}", hex(color.r), hex(color.g), hex(color.b));
    let mut svg =
        format!(r#"<svg width="{size}" height="{size}" viewBox="0 0 {size} {size}" fill="none" xmlns="http://www.w3.org/2000/svg">"#);
    for (index, bar) in bars.iter().enumerate() {
        let opacity = OPACITIES[(index + frame) % OPACITIES.len()];
        svg.push_str(&format!(r#"<rect fill="{fill}" opacity="{opacity}" {bar} />"#));
    }
    svg.push_str("</svg>");
    Some(svg)
}

/// The icon where nothing goes on any more (`AllIcons.Process.Step_passive`, `Big.Step_passive`).
pub fn resting(big: bool) -> crate::Icon {
    let (path, size) = if big { ("process/big/step_passive.svg", 32.) } else { ("process/step_passive.svg", 16.) };
    crate::icon::icon(path).size(gpui::px(size))
}

/// The icon, which turns while it is shown.
#[derive(Default)]
pub struct SpinningIcon {
    big: bool,
    frame: usize,
    /// The wait for the next frame, begun by a paint, so that a hidden icon stops.
    next: Option<Task<()>>,
}

impl SpinningIcon {
    /// One of 32 pixels.
    pub fn big() -> Self {
        Self { big: true, ..Self::default() }
    }
}

/// An icon of other pictures one after another while it is shown (`AsyncProcessIcon` with its own icons).
pub struct PicturesIcon {
    pictures: &'static [&'static str],
    shown: usize,
    /// As [`SpinningIcon`]'s.
    next: Option<Task<()>>,
}

impl PicturesIcon {
    /// The icon that shows them all in as long as the usual one turns once (`CYCLE_LENGTH`).
    pub fn new(pictures: &'static [&'static str]) -> Self {
        Self { pictures, shown: 0, next: None }
    }
}

impl Render for PicturesIcon {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const CYCLE: Duration = Duration::from_millis(125 * BARS.len() as u64);
        if self.next.is_none() {
            let delay = CYCLE / self.pictures.len() as u32;
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| {
                    this.shown = (this.shown + 1) % this.pictures.len();
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        crate::icon::icon(self.pictures[self.shown]).size(gpui::px(16.))
    }
}

/// The icon in the right top corner of a component's visible part while something goes on in it (`myBusyIcon` of `JBList`, `JBTable` and
/// `Tree`, placed by `AsyncProcessIcon.calculateBounds`).
#[derive(Default)]
pub struct BusyIcon(Option<Entity<SpinningIcon>>);

impl BusyIcon {
    /// `setPaintBusy`. Returns whether it changes anything.
    pub fn set(&mut self, busy: bool, cx: &mut App) -> bool {
        let changes = self.0.is_some() != busy;
        if changes {
            self.0 = busy.then(|| cx.new(|_| SpinningIcon::default()));
        }
        changes
    }

    pub fn is_shown(&self) -> bool {
        self.0.is_some()
    }

    /// The icon itself, for a place of its own.
    pub fn icon(&self) -> Option<Entity<SpinningIcon>> {
        self.0.clone()
    }

    /// The icon, for a corner that is `right` from the parent's right edge and `top` from its top.
    pub fn in_corner(&self, top: Pixels, right: Pixels) -> Option<gpui::Div> {
        self.0.clone().map(|icon| gpui::div().absolute().top(top).right(right).child(icon))
    }

    /// The same with a tooltip, for which it takes the mouse.
    pub fn with_tooltip(&self, id: &'static str, text: impl Into<SharedString>, right: Pixels) -> Option<gpui::Div> {
        let icon = crate::help_tooltip::tipped(id, text, self.0.clone()?);
        Some(gpui::div().absolute().top_0().right(right).occlude().child(icon))
    }
}

impl Render for SpinningIcon {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.next.is_none() {
            let delay = Duration::from_millis(cx.theme().int("ProgressIcon.delay", 125).max(1) as u64);
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| {
                    this.frame = (this.frame + 1) % BARS.len();
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        let (prefix, size) = if self.big { (BIG_PATH_PREFIX, 32.) } else { (PATH_PREFIX, 16.) };
        crate::icon::icon(format!("{prefix}{}", self.frame)).size(gpui::px(size))
    }
}
